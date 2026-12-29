<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="crates/t3k/assets/logo-on-light.png">
    <img src="crates/t3k/assets/logo.png" alt="Terminal 3000" width="420">
  </picture>
</p>

# Terminal 3000

A light, fast terminal for Windows with tabs, splits, layouts and Claude Code alerts.

> **Status: in development.** `t3k.exe` opens a window with a menu bar, tabs and split panes, and can open more windows, driven by the keyboard, the menu and the mouse (tab bar, pane headers, dividers), with paste, selection, mouse support in the panes, scrollback, names and colours for tabs and panes, and a settings file. It can be driven from the command line (`t3k split`, `t3k new-tab`, `t3k open --layout` and more), opens and saves layouts, and types the paths of files dropped on a pane. Still missing: copying dropped files and alerts. "Terminal 3000" and `t3k.exe` are working names.

## Why

A terminal of my own for many parallel Claude Code sessions, natively in Windows and in WSL. A mix of ideas from MobaXterm and Terminator with one goal above the others: **it has to be light and fast**.

Planned:

- cmd, Windows PowerShell, PowerShell 7 and every installed WSL distribution,
- tabs, each with any tree of splits (rows, columns, a grid such as 2x3),
- names and colours for tabs and for single panes,
- everything reachable from the menu, by a keyboard shortcut and from the command line,
- layouts in JSON and control of the running instance (`t3k new-tab`, `t3k split`, `t3k focus` ...),
- alerts when Claude Code waits for an answer (through hooks, without reading the screen),
- dropping files on a pane: copy them to the current directory or paste the path.

Out of scope: an SFTP browser, an X server, a session manager, plugins, Linux and macOS.

## Documentation

The user guide is in [docs/user](docs/user/README.md). It describes what works in the current development version.

## Stack

Rust, a native Windows application (no Electron, no WebView), `alacritty_terminal` for the terminal state and ConPTY, and an own GPU renderer with a glyph atlas.

## Installing

The [releases page](https://github.com/mstaniszczak/terminal3000/releases) holds an installer for each released version; if there is none yet, build from source. See [Installing](docs/user/installing.md).

## Building

Requirements: Windows 10/11, `rustup` (`rust-toolchain.toml` pins the Rust version), MSVC Build Tools.

```powershell
cargo build --release
.\target\release\t3k.exe --version
```

To build the installer, which needs Inno Setup 6, run `powershell -ExecutionPolicy Bypass -File scripts\build-installer.ps1` after `cargo build --release --locked` ([options](docs/user/installing.md#build-the-installer-yourself)).

Tests and lint:

```powershell
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

## Roadmap

| Step | Scope | State |
|---|---|---|
| 1 | one fast pane: ConPTY, GPU rendering, keyboard, mouse, clipboard | done |
| 2 | tabs, a tree of splits, names and colours, menu, configurable shortcuts | in progress |
| 3 | command line, layouts in JSON, local drag and drop | — |
| 4 | Claude Code alerts | — |
| 5 | drag and drop across a session (WSL) | — |

## License

[MIT](LICENSE).
