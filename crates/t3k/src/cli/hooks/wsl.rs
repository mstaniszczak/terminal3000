//! The settings file inside a WSL distribution, reached through `wsl.exe` as
//! the default user of the distribution. A file written from Windows through
//! `\\wsl.localhost` would get the mode of a new file and would take the place
//! of a symbolic link; from inside, both are kept.
//!
//! What is run is `/bin/sh` with `--exec` and a fixed script. Paths are
//! arguments of the script and never part of it, and content goes over
//! standard input.

use std::io::{self, Read, Write};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

use t3k_core::claude_settings::{MAX_BYTES, linux_file};

use super::{WriteError, Written};
use crate::platform;

/// How long one `wsl.exe` has to end. A virtual machine that is not running
/// yet takes some seconds.
const LIMIT: Duration = Duration::from_secs(30);
/// How long the output of a process that has ended is waited for.
const GRACE: Duration = Duration::from_secs(2);
/// How often the process is looked at.
const STEP: Duration = Duration::from_millis(10);
/// Longest part shown of what was said, in characters.
const MAX_REASON: usize = 300;
/// The process creation flag that keeps a console program without a window.
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// The exit codes of [`READ`] beside success and failure.
const NOT_A_FILE: i32 = 21;
const MISSING: i32 = 22;
/// The exit code of [`WRITE`] for a file that is not what was read.
const CHANGED: i32 = 23;

/// Prints at most `$2` bytes of the file `$1`.
const READ: &str = r#"
if [ -d "$1" ]; then exit 21; fi
if [ ! -e "$1" ]; then exit 22; fi
if [ ! -f "$1" ]; then exit 21; fi
exec head -c "$2" -- "$1"
"#;

/// Puts new content in the place of the file `$1` in one step, after copying
/// what is there to a new `$1.$2.bak`, whose name it prints. Standard input is
/// the content that was read, `$3` bytes, or none with `$3` `new` for a file
/// that was not there, followed by the new one, `$4` bytes. If the file is not
/// as read any more, nothing changes. A link is followed, and the file keeps
/// its mode; a new one gets the mode of any new file of the user. What holds
/// content for a while is for the user alone.
const WRITE: &str = r#"
set -eu
target=$1
if [ -e "$1" ] || [ -L "$1" ]; then
  target=$(readlink -f -- "$1") || { echo "the link $1 leads to no folder" >&2; exit 1; }
fi
folder=$(dirname -- "$target")
mkdir -p -- "$folder"
new=$folder/.t3k-$$.tmp
all=$folder/.t3k-$$.all
old=$folder/.t3k-$$.old
backup=
set -C
trap 'rm -f -- "$new" "$all" "$old" ${backup:+"$backup"}' EXIT
case $3 in new) had=0 ;; *) had=$3 ;; esac
(umask 077; : > "$all")
cat >| "$all"
[ "$(wc -c < "$all")" -eq $((had + $4)) ] ||
  { echo "only a part of the new content arrived" >&2; exit 1; }
if [ "$3" = new ]; then
  [ ! -e "$target" ] || exit 23
  : > "$new"
  cat -- "$all" >| "$new"
  mv -n -- "$new" "$target"
  [ ! -e "$new" ] || exit 23
else
  [ -e "$target" ] || exit 23
  [ -f "$target" ] || { echo "$1 is not a file" >&2; exit 1; }
  [ -w "$target" ] || { echo "$1 is read-only" >&2; exit 1; }
  (umask 077; : > "$old"; : > "$new")
  head -c "$had" -- "$all" >| "$old"
  name=$1.$2.bak
  number=0
  until (umask 077; : > "$name") 2>/dev/null; do
    number=$((number+1))
    [ -e "$name" ] && [ "$number" -lt 100 ] ||
      { echo "the backup $name cannot be created" >&2; exit 1; }
    name=$1.$2-$number.bak
  done
  backup=$name
  cp -p -- "$target" "$backup"
  cp -p -- "$target" "$new"
  tail -c +$((had + 1)) -- "$all" >| "$new"
  cmp -s -- "$old" "$target" || {
    [ "$?" -eq 1 ] && exit 23
    echo "$target cannot be compared with what was read" >&2; exit 1
  }
  mv -f -- "$new" "$target"
fi
trap - EXIT
rm -f -- "$all" "$old"
printf %s "$backup"
"#;

/// Runs `$1` in the login shell of the user, as in a terminal, so that what the
/// start-up files of the user export is there.
const IN_LOGIN_SHELL: &str = r#"
shell=$(getent passwd "$(id -u)" 2>/dev/null | cut -d: -f7)
[ -n "$shell" ] && [ -x "$shell" ] || shell=/bin/sh
exec "$shell" -l -i -c "$1" </dev/null
"#;
/// Readable by every shell: the quoted part is for `/bin/sh` alone. The marker
/// sets the answer apart from what start-up files print.
const SAY_FOLDERS: &str =
    r#"exec /bin/sh -c 'printf "\000t3k\000%s\000%s\000" "$HOME" "${CLAUDE_CONFIG_DIR-}"'"#;
const MARKER: &[u8] = b"\0t3k\0";

/// What a run of `wsl.exe` came to.
struct Ran {
    code: Option<i32>,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

/// One distribution.
pub struct Distro {
    name: String,
    wsl: PathBuf,
}

impl Distro {
    pub fn new(name: &str) -> Result<Self, String> {
        Ok(Self {
            name: name.to_owned(),
            wsl: platform::system_directory()?.join("wsl.exe"),
        })
    }

    /// Runs `program` in the distribution, without a shell of the user.
    fn run(&self, program: &[&str], input: &[u8]) -> Result<Ran, String> {
        let mut command = Command::new(&self.wsl);
        command
            .args(["-d", &self.name, "--exec"])
            .args(program)
            .creation_flags(CREATE_NO_WINDOW);
        run(command, input, LIMIT)
    }

    fn script(&self, script: &str, arguments: &[&str], input: &[u8]) -> Result<Ran, String> {
        let mut program = vec!["/bin/sh", "-c", script, "sh"];
        program.extend_from_slice(arguments);
        self.run(&program, input)
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    fn failed(&self, what: &str, why: &str) -> String {
        format!("{what} in the WSL distribution {}: {why}", self.name)
    }

    /// The settings file of the default user, where Claude Code looks for it.
    pub fn settings_file(&self) -> Result<String, String> {
        let failed = |why: String| {
            self.failed(
                "cannot ask where the settings are",
                &format!("{why}; name the file with --file"),
            )
        };
        let ran = self
            .script(IN_LOGIN_SHELL, &[SAY_FOLDERS], b"")
            .map_err(failed)?;
        let (home, config_dir) =
            folders(&ran.stdout).ok_or_else(|| failed(said(&ran, "the shell did not answer")))?;
        linux_file(&config_dir, &home)
    }

    /// The path under which the distribution sees the Windows file `path`.
    pub fn linux_path(&self, path: &str) -> Result<String, String> {
        let failed = |why: &str| self.failed(&format!("{path} is not reachable"), why);
        let ran = self
            .run(&["wslpath", "-u", path], b"")
            .map_err(|why| failed(&why))?;
        String::from_utf8(ran.stdout.clone())
            .ok()
            .map(|printed| printed.trim_end_matches('\n').to_owned())
            .filter(|printed| ran.code == Some(0) && printed.starts_with('/'))
            .ok_or_else(|| failed(&said(&ran, "wslpath gave no path")))
    }

    /// The content of `file`, or `None` if nothing is there.
    pub fn read(&self, file: &str) -> Result<Option<Vec<u8>>, String> {
        let failed = |why: &str| self.failed(&format!("{file} cannot be read"), why);
        // One byte more than is edited, so that a larger file is told apart.
        let limit = (MAX_BYTES + 1).to_string();
        let ran = self
            .script(READ, &[file, &limit], b"")
            .map_err(|why| failed(&why))?;
        match ran.code {
            Some(0) => Ok(Some(ran.stdout)),
            Some(MISSING) => Ok(None),
            Some(NOT_A_FILE) => Err(failed("it is not a file")),
            _ => Err(failed(&said(&ran, "the reading failed"))),
        }
    }

    /// Puts `after` in the place of the content `before` of `file`, `None` for
    /// a file that is not there, in one step, and keeps a backup of what was
    /// there, whose name ends in `suffix` and `.bak`. Nothing is written if the
    /// file is not as `before` says any more.
    pub fn write(
        &self,
        file: &str,
        before: Option<&[u8]>,
        after: &[u8],
        suffix: &str,
    ) -> Result<Written, WriteError> {
        let failed =
            |why: &str| WriteError::Failed(self.failed(&format!("{file} cannot be written"), why));
        let had = before.map_or_else(|| "new".to_owned(), |before| before.len().to_string());
        let size = after.len().to_string();
        let input = [before.unwrap_or_default(), after].concat();
        let ran = self
            .script(WRITE, &[file, suffix, &had, &size], &input)
            .map_err(|why| failed(&why))?;
        match ran.code {
            Some(0) => {
                let backup = String::from_utf8_lossy(&ran.stdout).into_owned();
                Ok(Written {
                    backup: Some(backup).filter(|backup| !backup.is_empty()),
                    displaced: false,
                })
            }
            Some(CHANGED) => Err(WriteError::Changed),
            _ => Err(failed(&said(&ran, "the writing failed"))),
        }
    }
}

/// `HOME` and `CLAUDE_CONFIG_DIR` out of what [`SAY_FOLDERS`] printed.
fn folders(printed: &[u8]) -> Option<(String, String)> {
    let after = printed
        .windows(MARKER.len())
        .rposition(|window| window == MARKER)?
        + MARKER.len();
    let mut parts = printed.get(after..)?.split(|&byte| byte == 0);
    let mut part = || String::from_utf8(parts.next()?.to_vec()).ok();
    let home = part()?;
    let config_dir = part()?;
    // Each of the two ends in a zero.
    parts.next()?;
    Some((home, config_dir))
}

/// Why a run failed, from what it printed: the last line of the error output,
/// which the tools of a script write, else the first one of the standard
/// output, where `wsl.exe` says what went wrong with itself, in UTF-16. A run
/// that ended with success and still did not do its part is `otherwise`.
fn said(ran: &Ran, otherwise: &str) -> String {
    if ran.code == Some(0) {
        return otherwise.to_owned();
    }
    let text = |bytes: &[u8]| {
        if bytes.contains(&0) {
            let units: Vec<u16> = bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|pair| u16::from_le_bytes(*pair))
                .collect();
            String::from_utf16_lossy(&units)
        } else {
            String::from_utf8_lossy(bytes).into_owned()
        }
    };
    let (errors, printed) = (text(&ran.stderr), text(&ran.stdout));
    let full = |line: &&str| !line.trim_start_matches('\u{feff}').trim().is_empty();
    errors
        .lines()
        .rfind(full)
        .or_else(|| printed.lines().find(full))
        .map(|line| {
            line.trim_start_matches('\u{feff}')
                .trim()
                .chars()
                .take(MAX_REASON)
                .map(|c| if c.is_control() { '?' } else { c })
                .collect()
        })
        .unwrap_or_else(|| match ran.code {
            Some(code) => format!("wsl.exe ended with code {code}"),
            None => otherwise.to_owned(),
        })
}

/// Ends and collects a child that did not end by itself.
struct Ended(Child);

impl Drop for Ended {
    fn drop(&mut self) {
        if !matches!(self.0.try_wait(), Ok(Some(_))) {
            // It may have ended meanwhile, and nothing is left to do then.
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

/// Reads a stream on a thread of its own, so that the limit holds for a process
/// that does not end. The thread ends with the pipe.
fn collect(mut stream: impl Read + Send + 'static) -> io::Result<Receiver<Vec<u8>>> {
    let (send, collected) = mpsc::sync_channel(1);
    thread::Builder::new()
        .name("t3k-wsl-output".to_owned())
        .spawn(move || {
            let mut kept = Vec::new();
            let limit = u64::try_from(MAX_BYTES).map_or(u64::MAX, |max| max.saturating_add(1));
            // What could not be read is missing from the answer, which the
            // readers of it take as no answer.
            let _ = (&mut stream).take(limit).read_to_end(&mut kept);
            let _ = io::copy(&mut stream, &mut io::sink());
            // Nobody listens any more after the limit.
            let _ = send.send(kept);
        })?;
    Ok(collected)
}

/// Runs `command` with `input` until it ends or `limit` passes, when it is
/// killed.
fn run(mut command: Command, input: &[u8], limit: Duration) -> Result<Ran, String> {
    let failed = |error: io::Error| format!("wsl.exe could not be run: {error}");
    let none = || "wsl.exe could not be run: it has no streams".to_owned();
    let deadline = Instant::now() + limit;
    let child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(failed)?;
    let mut child = Ended(child);
    let stdout = collect(child.0.stdout.take().ok_or_else(none)?).map_err(failed)?;
    let stderr = collect(child.0.stderr.take().ok_or_else(none)?).map_err(failed)?;
    let mut stdin = child.0.stdin.take().ok_or_else(none)?;
    let input = input.to_vec();
    // Written beside the waiting: a process that does not read must not hold
    // this one up. The thread ends with the pipe.
    thread::Builder::new()
        .name("t3k-wsl-input".to_owned())
        .spawn(move || {
            // A process that does not read says so by how it ends.
            let _ = stdin.write_all(&input);
        })
        .map_err(failed)?;
    let status = loop {
        if let Some(status) = child.0.try_wait().map_err(failed)? {
            break status;
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "wsl.exe did not answer within {} seconds",
                limit.as_secs()
            ));
        }
        thread::sleep(STEP);
    };
    let printed = |from: Receiver<Vec<u8>>| {
        from.recv_timeout(GRACE)
            .map_err(|_| "the output of wsl.exe could not be read".to_owned())
    };
    Ok(Ran {
        code: status.code(),
        stdout: printed(stdout)?,
        stderr: printed(stderr)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_folders_are_taken_from_behind_the_noise_of_start_up_files() {
        let answer = |printed: &[u8]| folders(printed);
        let both = |home: &str, config: &str| Some((home.to_owned(), config.to_owned()));
        assert_eq!(answer(b"hello\n\0t3k\0/home/me\0\0"), both("/home/me", ""));
        assert_eq!(
            answer("\0t3k\0/home/me\0/srv/a b/ż\0bye".as_bytes()),
            both("/home/me", "/srv/a b/ż")
        );
        for unfinished in [
            &b""[..],
            b"/home/me\n",
            b"\0t3k\0",
            b"\0t3k\0/home/me\0",
            b"\0t3k\0/home/me\0/srv",
            b"\0t3k\0\xff\0\0",
        ] {
            assert_eq!(answer(unfinished), None, "{unfinished:?}");
        }
    }

    #[test]
    fn what_failed_is_said_in_one_line() {
        let ran = |code, stdout: &[u8], stderr: &[u8]| Ran {
            code,
            stdout: stdout.to_vec(),
            stderr: stderr.to_vec(),
        };
        let wsl: Vec<u8> = "\r\nThere is no distribution.\r\nError code: x\r\n"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert_eq!(
            said(&ran(Some(-1), &wsl, b""), "x"),
            "There is no distribution."
        );
        assert_eq!(
            said(&ran(Some(1), b"out", b"noise\ncp: no\x1b\n\n"), "x"),
            "cp: no?"
        );
        assert_eq!(
            said(&ran(Some(3), b"", b""), "x"),
            "wsl.exe ended with code 3"
        );
        assert_eq!(said(&ran(Some(0), b"noise", b""), "x"), "x");
    }

    /// A program of this system, which stands for `wsl.exe`.
    fn system32(name: &str) -> Command {
        Command::new(
            platform::system_directory()
                .expect("a system folder")
                .join(name),
        )
    }

    /// The first WSL distribution that is not one of Docker and starts.
    fn distribution() -> Option<Distro> {
        let listed = system32("wsl.exe").args(["-l", "-q"]).output().ok()?;
        if !listed.status.success() {
            return None;
        }
        let units: Vec<u16> = listed
            .stdout
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .collect();
        let name = String::from_utf16_lossy(&units)
            .lines()
            .map(str::trim)
            .find(|name| !name.is_empty() && !name.starts_with("docker-"))?
            .to_owned();
        let distro = Distro::new(&name).ok()?;
        (distro.run(&["true"], b"").ok()?.code == Some(0)).then_some(distro)
    }

    /// A folder that `mktemp` made under `/tmp` of a distribution, removed with
    /// the value.
    struct Linux {
        distro: Distro,
        folder: String,
    }

    impl Linux {
        fn new() -> Option<Self> {
            let distro = distribution()?;
            let made = distro
                .run(&["mktemp", "-d", "/tmp/t3k-hooks-unit-XXXXXXXXXX"], b"")
                .ok()?;
            let folder = String::from_utf8(made.stdout).ok()?.trim_end().to_owned();
            // Only what was made here is ever removed.
            (made.code == Some(0) && folder.starts_with("/tmp/t3k-hooks-unit-"))
                .then_some(Self { distro, folder })
        }

        fn listed(&self) -> String {
            let ran = self.distro.run(&["ls", "-A", &self.folder], b"");
            String::from_utf8(ran.expect("listed").stdout).expect("UTF-8")
        }
    }

    impl Drop for Linux {
        fn drop(&mut self) {
            // What could not be removed is a few small files under `/tmp`.
            let _ = self.distro.run(&["rm", "-rf", "--", &self.folder], b"");
        }
    }

    #[test]
    fn a_file_of_a_distribution_that_is_not_as_read_is_left_alone() {
        let Some(linux) = Linux::new() else {
            eprintln!("SKIPPED: no WSL distribution that starts");
            return;
        };
        let file = format!("{}/settings.json", linux.folder);
        let write = |before: Option<&[u8]>, after: &str| {
            linux.distro.write(&file, before, after.as_bytes(), "t3k-x")
        };
        let read = || linux.distro.read(&file).expect("read");

        // Gone since it was read.
        assert_eq!(write(Some(b"one"), "two"), Err(WriteError::Changed));
        assert_eq!(linux.listed(), "");
        assert_eq!(write(None, "one"), Ok(Written::default()));
        // Appeared since it was looked for.
        assert_eq!(write(None, "two"), Err(WriteError::Changed));
        // Changed since it was read, also to something of the same length.
        for stale in ["oNe", "", "one and more"] {
            let written = write(Some(stale.as_bytes()), "two");
            assert_eq!(written, Err(WriteError::Changed), "{stale:?}");
        }
        assert_eq!(read().as_deref(), Some(&b"one"[..]));
        assert_eq!(linux.listed(), "settings.json\n");

        let written = write(Some(b"one"), "two").expect("written");
        assert_eq!(written.backup, Some(format!("{file}.t3k-x.bak")));
        assert_eq!(read().as_deref(), Some(&b"two"[..]));
        assert_eq!(linux.listed(), "settings.json\nsettings.json.t3k-x.bak\n");
    }

    #[test]
    fn a_process_gets_its_input_and_gives_its_output() {
        // `sort` reads all of its input and prints it sorted.
        let ran = run(system32("sort.exe"), b"b\r\na\r\n", LIMIT).expect("runs");
        assert_eq!((ran.code, ran.stdout), (Some(0), b"a\r\nb\r\n".to_vec()));
    }

    #[test]
    fn a_process_that_passes_the_limit_is_given_up() {
        // Ends by itself after about half a minute, and reads nothing.
        let mut command = system32("ping.exe");
        command.args(["-n", "30", "127.0.0.1"]);
        let started = Instant::now();
        // More than a pipe holds, so that the writing waits.
        let input = vec![b'x'; 1024 * 1024];
        let outcome = run(command, &input, Duration::from_millis(200));
        assert_eq!(
            outcome.err().as_deref(),
            Some("wsl.exe did not answer within 0 seconds")
        );
        assert!(started.elapsed() < Duration::from_secs(20));
    }
}
