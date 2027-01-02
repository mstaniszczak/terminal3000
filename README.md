<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="crates/t3k/assets/logo-on-light.png">
    <img src="crates/t3k/assets/logo.png" alt="Terminal 3000" width="420">
  </picture>
</p>

# Terminal 3000

A light, fast terminal for Windows with tabs, splits, layouts and Claude Code alerts.

> **Status: early version.** `t3k.exe` runs cmd, PowerShell and WSL shells in tabs, split panes and several windows, with layouts, control from the command line, alerts for Claude Code once its hooks are added, and dropping files to copy them, send them through a session or type their paths. Things may still change. "Terminal 3000" and `t3k.exe` are working names.

## Why

A terminal of my own for many parallel Claude Code sessions, natively in Windows and in WSL. A mix of ideas from MobaXterm and Terminator with one goal above the others: **it has to be light and fast**.

## Features

### Light and fast

- A native Win32 program with its own GPU renderer: no Electron, no web view.
- No frame loop: it waits for input and output and draws when something changes.
- Hidden tabs go on reading their programs' output, but are never drawn.
- Each pane keeps a limited scrollback: 5,000 lines unless you set another number, up to 100,000.

### Shells

- Windows PowerShell (the default), PowerShell 7, Command Prompt and WSL, the default distribution or one you name.
- Shell profiles of your own, and any program in place of a shell.
- A new tab, split or window starts in the current folder of the pane it comes from, where the shell reports it.

More: [settings: shells and profiles](docs/user/settings.md#shell), [shell integration](docs/user/settings.md#shell-integration).

### Tabs, panes and windows

- Tabs, each split into panes side by side, one above another or in a grid.
- Resize panes with the mouse or the keyboard, drag one by its header to another place, tab or window, zoom one to fill its tab.
- Several windows in one program; starting `t3k` again opens another.
- Names and colours for tabs and panes, and jump numbers that take you to a pane with `Alt`+`1` to `9`.
- Type in all panes of a tab at once.
- It asks before you close something in which a program still runs.

More: [getting started](docs/user/getting-started.md#tabs-and-panes), [mouse and scrolling](docs/user/mouse-and-scrolling.md).

### Keyboard, menu and mouse

- Shortcuts you can change, such as `Ctrl+Shift+T` for a new tab and `Ctrl+Shift+E` or `Ctrl+Shift+O` to split.
- A native menu bar, which you can hide, and menus on tabs and pane headers.
- Works with AltGr and dead keys. The kitty keyboard protocol can be turned on.
- Programs that use the mouse get it; hold `Shift` to select instead.

More: [keyboard](docs/user/keyboard.md), [menus](docs/user/getting-started.md#the-menu).

### Text

- Select words, lines or rectangular blocks; copy and paste.
- A question before pasting several lines into a program that would run them.
- Programs can put text on your clipboard, only from the pane you are in.
- Search a pane and its scrollback (`Ctrl+Shift+F`).
- `Ctrl`+click opens web links, also the hyperlinks that programs set, showing the address first.
- Text size in the settings, and zoom while you work.

More: [clipboard and selection](docs/user/clipboard-and-selection.md), [searching](docs/user/searching.md), [links](docs/user/mouse-and-scrolling.md#links), [text size](docs/user/mouse-and-scrolling.md#text-size).

### Looks

- A fixed-width font of your choice, and your own colours for the panes.
- Powerline and box drawing characters drawn by the terminal itself, whatever the font.
- Choose when the tab bar and the pane headers are shown.

More: [font and colours](docs/user/settings.md#font_family), [fonts and prompt symbols](docs/user/getting-started.md#fonts-and-prompt-symbols).

### Layouts and sessions

- Save windows, tabs and panes to a JSON file and open them again.
- A layout can give each pane its folder, shell and a first line to run.
- Optionally, what you had open comes back at the next start, with new shells (`restore_session`); **File > Exit** closes all windows and keeps them all.

More: [layouts](docs/user/layouts.md), [restoring the session](docs/user/session.md).

### Control from the command line

- `t3k split`, `new-tab`, `new-window`, `focus`, `open` and `save-layout`, for you and for scripts in your panes.
- `new-tab`, `new-window` and `open` start the terminal if it is not running.
- Answers are JSON, with exit codes.
- Also `t3k hooks` (below), `--no-restore`, `--help` and `--version`.

More: [control from the command line](docs/user/command-line.md).

### Claude Code alerts

- Tabs and pane headers show when a session waits for you, has failed or has finished, through hooks and not by reading the screen.
- `Ctrl+Shift+J` goes to the next pane that waits; the taskbar button of a window in the background flashes.
- `t3k hooks install` and `uninstall` show the change to the settings of Claude Code first, make it with `--apply` and keep a backup; also for WSL.
- Other programs can ask for you with a notification (`OSC 9` or `OSC 777`).

More: [Claude Code alerts](docs/user/claude-code-alerts.md).

### Dropping files

- Drop files or folders on a pane to copy them into the folder of its shell, also in WSL, asking before anything is overwritten.
- Send files through a session (`ssh`, `docker` or `podman`, `kubectl`, `gcloud compute ssh`, `wsl`) to the shell at the other end, with no second login. It asks first, and takes plain files only, up to 100 files and 100 MB.
- For a large send, it can copy an `scp`, `docker cp`, `podman cp` or `gcloud compute scp` command instead, for the sessions where it can make one.
- Or type the paths, quoted for the shell in the pane, without pressing `Enter`.

More: [dropping files](docs/user/dropping-files.md).

### Settings, errors and installing

- One JSON settings file, read again with **File > Reload settings**.
- Comments and trailing commas are allowed in the settings and in your layout files.
- Errors show in the window and go to a log. A shell that ends leaves its pane and output in place.
- An installer for you alone or for all users, with `t3k` on `PATH` if you like; upgrade by running the newer one.
- An optional newer console host, the one Windows Terminal ships.

More: [settings](docs/user/settings.md), [troubleshooting](docs/user/troubleshooting.md), [installing](docs/user/installing.md), [the console host](docs/user/console-host.md).

Out of scope: an X server of its own, plugins loaded into the program, Linux and macOS.

## Compared with other terminals

How Terminal 3000 stands next to four terminals that run on Windows. It is younger and smaller than all of them, and the table also shows what it does not do.

| | Terminal 3000 | Windows Terminal | WezTerm | Alacritty | MobaXterm |
|---|---|---|---|---|---|
| Tabs | yes | yes | yes | no | yes |
| Split panes | yes: rows, columns, grids | yes | yes | no | two or four terminals side by side |
| Names and colours for tabs | yes, also for single panes | yes | name: yes; colour: by Lua script | no tabs | yes |
| Typing in all panes of a tab at once | yes | yes | by Lua script or plugin | no | yes |
| Search in the scrollback | yes | yes | yes | yes | yes |
| Links opened with a click | yes | yes | yes | yes | yes |
| Font and colours of your choice | yes | yes | yes | yes | yes |
| Layouts of tabs and panes in a file | yes (JSON) | startup actions in the settings | by Lua script | no | a group of saved sessions |
| Windows, tabs and panes back at the next start | yes, as an option | yes, as an option | by plugin | no | not documented |
| Commands for the running terminal | yes (`t3k split`, `new-tab`, `focus`, `open` ...) | yes (`wt -w 0 ...`) | yes (`wezterm cli ...`) | not on Windows | partly (`-newtab`) |
| Alerts when Claude Code waits, failed or finished | yes, through its hooks | not documented | not documented | not documented | not documented |
| Notifications that programs ask for (`OSC 9`, `OSC 777`) | yes, as a mark on the tab and pane | in the preview version | yes | no | not documented |
| Files dropped on the terminal | typed as paths, copied into the folder of the shell, or sent through `ssh` and containers | pasted as paths | pasted as paths | pasted as paths | uploaded when dropped on its SFTP browser |
| Font ligatures | no | yes | yes | no | yes |
| Images in the terminal | no | yes (sixel) | yes | no | yes (sixel, as an option) |
| Scripting and plugins | no | extensions of the settings | yes (Lua) | no | macros and plugins |
| Sessions that outlive the window | no | no | yes | no | no |
| SSH client with saved sessions, SFTP browser, X server | no; `ssh` runs in a pane like any program | SSH profiles | SSH client and SSH domains | no | yes, all three |
| Runs on | Windows | Windows | Windows, Linux, macOS, BSD | Windows, Linux, macOS, BSD | Windows |
| Licence | MIT | MIT | MIT | Apache-2.0 | free Home edition with limits, paid Professional edition |

Taken in January 2027 from the public documentation of each project (Windows Terminal 1.25, WezTerm, Alacritty 0.17, MobaXterm 26.7). "Not documented" means that I found no statement either way. If a cell is wrong or out of date, please open an issue.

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
| 6 | search, text size and zoom, links, font and colours, restoring the session | done |
| 7 | a docked tree of saved sessions, with `ssh` hosts | planned |
| 8 | more commands and a stream of events for scripts | planned |
| 9 | font ligatures | planned |
| 10 | images in the terminal | planned |
| 11 | sessions that outlive the window | planned |
| 12 | the files of a remote session beside the tree | planned |

## License

[MIT](LICENSE).
