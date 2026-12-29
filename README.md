<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="crates/t3k/assets/logo-on-light.png">
    <img src="crates/t3k/assets/logo.png" alt="Terminal 3000" width="420">
  </picture>
</p>

# Terminal 3000

A light, fast terminal for Windows with tabs, splits, layouts and Claude Code alerts.

> **Status: first release.** `t3k.exe` runs cmd, PowerShell and WSL shells in tabs, split panes and several windows, with layouts, control from the command line, alerts for Claude Code once its hooks are added, and dropping files to copy them, send them through a session or type their paths. It is an early version, so things may still change. "Terminal 3000" and `t3k.exe` are working names.

## Why

A terminal of my own for many parallel Claude Code sessions, natively in Windows and in WSL. A mix of ideas from MobaXterm and Terminator with one goal above the others: **it has to be light and fast**.

What it does:

- runs cmd, Windows PowerShell, PowerShell 7 and WSL distributions (the default one, or one you name),
- tabs, each split into panes in rows, columns or a grid such as 2x3,
- names and colours for tabs and for single panes,
- a menu bar, keyboard shortcuts you can change, and the mouse,
- commands to open panes, tabs and windows, move the focus, and open and save layouts (`t3k split`, `t3k new-tab`, `t3k focus`, `t3k open` ...),
- layouts in JSON,
- typing in all panes of a tab at once,
- search in the scrollback of a pane, a text size you can set and zoom, and links you open with `Ctrl`+click,
- a font and colours of your choice for the panes,
- the windows, tabs and panes of the last run opened again at start, when you turn that on,
- alerts when Claude Code waits for an answer, failed or finished (through hooks, without reading the screen),
- dropping files on a pane: copy them into the folder of the shell, send them through a session such as `ssh` to the shell at the other end, or type their paths.

Out of scope: an SFTP browser, an X server, a session manager, plugins, Linux and macOS.

## Documentation

The user guide is in [docs/user](docs/user/README.md). It describes what works in the current source; a released version can be older.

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
| 2 | tabs, a tree of splits, names and colours, menu, configurable shortcuts | done |
| 3 | command line, layouts in JSON, local drag and drop | done |
| 4 | Claude Code alerts | done |
| 5 | drag and drop across a session (`ssh`, containers, WSL) | done |

## License

[MIT](LICENSE).
