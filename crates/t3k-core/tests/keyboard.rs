//! The keyboard protocol through a real ConPTY: a stand-in program in WSL asks
//! for flags, queries them and shows the bytes it gets for the keys sent.

#![forbid(unsafe_code)]

mod common;

use std::process::Command;

use common::{Shell, TIMEOUT, WSL_DISTRO, run_bounded, wsl, wsl_available};
use t3k_core::alacritty_terminal::term::TermMode;
use t3k_core::input::{KeyEvent, Mods, encode_key, encode_release};
use t3k_core::{PaneConfig, ShellCommand};

/// Writes what it is told to (`@`, the bytes in hexadecimal, `$`) and shows
/// every other byte it reads in hexadecimal.
const STAND_IN: &str = r"
import os, tty
tty.setraw(0)
os.write(1, b'READY')
buf = b''
while True:
    data = os.read(0, 4096)
    if not data:
        break
    buf += data
    while buf:
        if buf[:1] == b'@':
            end = buf.find(b'$')
            if end < 0:
                break
            os.write(1, bytes.fromhex(buf[1:end].decode()))
            buf = buf[end + 1:]
        else:
            end = buf.find(b'@')
            end = len(buf) if end < 0 else end
            os.write(1, ''.join('%02x ' % b for b in buf[:end]).encode())
            buf = buf[end:]
";

/// What the stand-in program is written in.
const PYTHON: &str = "/usr/bin/python3";

/// Whether the distribution can run the program. Prints why not.
fn python_available() -> bool {
    let mut probe = Command::new(wsl().program);
    let args = ["-d", WSL_DISTRO, "--exec", PYTHON, "-c", "import os, tty"];
    match run_bounded(probe.args(args)) {
        Ok(status) if status.success() => true,
        Ok(status) => {
            eprintln!("SKIPPED: {WSL_DISTRO} has no usable {PYTHON}: {status}");
            false
        }
        Err(reason) => {
            eprintln!("SKIPPED: {PYTHON} in {WSL_DISTRO}: {reason}");
            false
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<Vec<_>>()
        .join(" ")
}

struct StandIn {
    shell: Shell,
    step: u32,
}

impl StandIn {
    fn start() -> Self {
        let args = ["-d", WSL_DISTRO, "--exec", PYTHON, "-c", STAND_IN];
        let mut config = PaneConfig::new(ShellCommand::new(wsl().program, args));
        config.kitty_keyboard = true;
        let shell = Shell::start_with(config);
        shell.until_row("READY");
        Self { shell, step: 0 }
    }

    /// Has the program write `output` and begin a new row on the screen that
    /// is shown then, and waits until the terminal has exactly the flags
    /// `flags`. Returns how the row starts.
    fn tell(&mut self, output: &str, flags: TermMode) -> String {
        self.step += 1;
        let mark = format!("[{}]", self.step);
        let command = format!(
            "@{}$",
            hex(format!("{output}\r\n{mark} ").as_bytes()).replace(' ', "")
        );
        self.shell
            .pane
            .write_input(command.as_bytes())
            .expect("input is accepted");
        self.shell.until(&mark, |shell| {
            shell.screen().iter().any(|row| row.starts_with(&mark))
                && shell.pane.mode() & TermMode::KITTY_KEYBOARD_PROTOCOL == flags
        });
        mark
    }

    /// Waits for the row of `mark` to show that `expected` arrived.
    fn got(&self, mark: &str, expected: &str) {
        let row = format!("{mark} {}", hex(expected.as_bytes()));
        assert!(
            self.shell.wait(TIMEOUT, &mut |shell| shell.has_row(&row)),
            "expected {row:?}, screen:\n{}",
            self.shell.screen().join("\n")
        );
    }

    /// Sends the key as the window would, with the mode of the pane.
    fn press(&self, event: &KeyEvent) {
        let bytes = encode_key(event, self.shell.pane.mode()).expect("a key with bytes");
        self.shell.pane.write_input(&bytes).expect("accepted");
    }

    fn release(&self, event: &KeyEvent) {
        let bytes = encode_release(event, event, self.shell.pane.mode()).expect("a release");
        self.shell.pane.write_input(&bytes).expect("accepted");
    }

    /// One step: the program writes `output`, the key is pressed, the program
    /// gets `expected`.
    fn key(&mut self, output: &str, flags: TermMode, event: &KeyEvent, expected: &str) {
        let mark = self.tell(output, flags);
        self.press(event);
        self.got(&mark, expected);
    }
}

fn key(vk: u16, mods: Mods, text: &str, unshifted: char) -> KeyEvent {
    KeyEvent {
        vk,
        mods,
        text: text.to_owned(),
        unshifted: Some(unshifted),
        ..KeyEvent::default()
    }
}

const fn mods(shift: bool, ctrl: bool, alt: bool) -> Mods {
    Mods {
        shift,
        ctrl,
        alt,
        win: false,
    }
}

#[test]
fn a_program_turns_the_protocol_on_and_off() {
    if !wsl_available() || !python_available() {
        return;
    }
    let none = TermMode::empty();
    let disambiguate = TermMode::DISAMBIGUATE_ESC_CODES;
    let events = TermMode::REPORT_EVENT_TYPES;
    let alternates = TermMode::REPORT_ALTERNATE_KEYS;
    let all = TermMode::REPORT_ALL_KEYS_AS_ESC;
    let text = TermMode::REPORT_ASSOCIATED_TEXT;

    let alt_v = key(u16::from(b'V'), mods(false, false, true), "v", 'v');
    let alt_shift_v = key(u16::from(b'V'), mods(true, false, true), "V", 'v');
    let caps_alt_v = KeyEvent {
        caps_lock: true,
        ..key(u16::from(b'V'), mods(false, false, true), "V", 'v')
    };
    let shift_enter = key(0x0D, mods(true, false, false), "\r", '\r');
    let ctrl_a = key(u16::from(b'A'), mods(false, true, false), "\x01", 'a');
    let a = key(u16::from(b'A'), mods(false, false, false), "a", 'a');
    let altgr_z = key(u16::from(b'Z'), mods(false, true, true), "ż", 'z');

    let mut program = StandIn::start();

    program.key("", none, &alt_v, "\x1bv");
    program.key("", none, &alt_shift_v, "\x1bV");
    program.key("", none, &caps_alt_v, "\x1bV");
    program.key("", none, &shift_enter, "\x1b\r");

    // Flag 1, and the query is answered.
    let mark = program.tell("\x1b[>1u\x1b[?u", disambiguate);
    program.got(&mark, "\x1b[?1u");
    program.key("", disambiguate, &alt_v, "\x1b[118;3u");
    program.key("", disambiguate, &caps_alt_v, "\x1b[118;67u");
    program.key("", disambiguate, &shift_enter, "\x1b[13;2u");
    program.key("", disambiguate, &altgr_z, "ż");

    // Flags 1 and 2: press, repeat, release.
    let mark = program.tell("\x1b[>3u", disambiguate | events);
    program.press(&ctrl_a);
    program.press(&KeyEvent {
        repeat: true,
        ..ctrl_a.clone()
    });
    program.release(&ctrl_a);
    program.got(&mark, "\x1b[97;5u\x1b[97;5:2u\x1b[97;5:3u");

    // Each flag alone that leaves Alt+V as it was, or not.
    program.key("\x1b[=2u", events, &alt_v, "\x1bv");
    program.key("\x1b[=4u", alternates, &alt_v, "\x1bv");
    program.key("\x1b[=16u", text, &alt_v, "\x1bv");
    program.key("\x1b[=8u", all, &alt_v, "\x1b[118;3u");

    // Flags 1, 8 and 16.
    program.key("\x1b[>25u", disambiguate | all | text, &a, "\x1b[97;;97u");
    program.key("", disambiguate | all | text, &alt_v, "\x1b[118;3u");

    // A pop restores the entry below, and popping all of them the legacy keys.
    program.key("\x1b[<u", disambiguate | events, &shift_enter, "\x1b[13;2u");
    program.key("\x1b[<9u", none, &shift_enter, "\x1b\r");

    // The alternate screen has a stack of its own.
    program.key("\x1b[>1u", disambiguate, &shift_enter, "\x1b[13;2u");
    program.key("\x1b[?1049h", none, &shift_enter, "\x1b\r");
    program.key("\x1b[>8u", all, &a, "\x1b[97u");
    program.key("\x1b[?1049l", disambiguate, &shift_enter, "\x1b[13;2u");
    program.key("\x1b[?1049h", all, &a, "\x1b[97u");
    program.key("\x1b[?1049l\x1b[<u", none, &shift_enter, "\x1b\r");
}
