# Getting started

This page shows you how to build Terminal 3000, start it, run a shell in it and close it.

## Requirements

- Windows 10 or Windows 11.
- The Cascadia Mono or Consolas font.
- To build it: [`rustup`](https://rustup.rs/) and the MSVC Build Tools.

## Build it

There is no ready-made download yet, so you build the program from its source code. In PowerShell, in the folder with the source, run:

```powershell
cargo build --release
```

`rustup` picks the Rust version the project asks for. The program is written to `target\release\t3k.exe`.

## Start it

```powershell
.\target\release\t3k.exe
```

You can also double-click `t3k.exe` in File Explorer.

The program currently has a console window of its own besides the terminal window:

- If you double-click `t3k.exe`, an extra console window opens. Leave it open. Closing it ends the terminal.
- If you start it from a shell, that shell may wait until you close the terminal.

## What you see

A window with a tab bar at the top. Below it, Windows PowerShell runs in a pane of 120 columns by 30 rows. There is no menu.

The bar shows the one tab of the window. Its label is the title that the program in the pane has set, or the name of the program, `powershell`, if it has set none. A long label is cut off with `…`. The `×` on the tab and the `+` next to it do not work yet: clicking or turning the wheel on the tab bar does nothing.

If you start `t3k.exe` from a shell, PowerShell in the new window starts in the same folder as that shell.

The window title is the title of the program in the pane, followed by ` - Terminal 3000`. Until PowerShell sets a title of its own, Windows gives it the full path of `powershell.exe`, so that path is what a new window shows. A pane without any title leaves the window called `Terminal 3000`.

You can move and resize the window as usual. The program inside is told the new size.

## Run WSL or another shell

The window always starts with Windows PowerShell. To use something else, start it from there:

| To run | Type |
|---|---|
| Your default WSL distribution | `wsl` |
| A particular distribution | `wsl -d <name>` |
| Command Prompt | `cmd` |
| PowerShell 7, if installed | `pwsh` |

Type `exit` to return to PowerShell.

## Command line options

| Option | What it does |
|---|---|
| `-h`, `--help` | Prints help and exits |
| `-V`, `--version` | Prints the version and exits |

The `dev` commands listed in the help are tools for working on Terminal 3000, not for daily use.

## Close it

Close the window with its close button or `Alt+F4`.

**You are not asked to confirm.** Programs still running in the window are ended, so save your work first.

If you type `exit` in the first shell, the shell ends but the window stays open, so you can still read and copy the output. See [When the shell ends](troubleshooting.md#when-the-shell-ends).
