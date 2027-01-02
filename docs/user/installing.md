# Installing

This page shows you how to get Terminal 3000 with its installer, upgrade it, remove it and build the installer yourself.

You do not have to install it. You can also [build the program and run it](getting-started.md#build-it) from where it was built.

## Requirements

- Windows 10 version 1809 (build 17763) or later, or Windows 11.
- A 64-bit (x64) PC. On Windows on Arm, Windows must be able to run x64 programs.
- The Cascadia Mono or Consolas font.

The installed program does not need the Visual C++ runtime.

## Get the installer

The [releases page](https://github.com/mstaniszczak/terminal3000/releases) of the project holds an installer for each released version. If there is none yet, [build the installer yourself](#build-the-installer-yourself) or just [build the program](getting-started.md#build-it).

A release has two files to download:

| File | What it is |
|---|---|
| `terminal3000-<version>-x64-setup.exe` | The installer |
| `SHA256SUMS.txt` | The SHA-256 of the installer |

### Check the download

In PowerShell, in the folder with both files, run this with the version you downloaded in place of `<version>`:

```powershell
(Get-FileHash .\terminal3000-<version>-x64-setup.exe -Algorithm SHA256).Hash
Get-Content .\SHA256SUMS.txt
```

The two long values must be the same. Capital and small letters do not matter. If they differ, do not run the file.

The installer is not signed, so Windows may warn you before it runs it.

## Run the installer

Setup asks:

| Question | Choices |
|---|---|
| Who to install for | Only you, which needs no administrator rights, or all users, which asks for them |
| The folder | By default `%LOCALAPPDATA%\Programs\Terminal 3000` for you, and `Terminal 3000` in Program Files for all users |
| **Add the folder of the program to PATH, so that "t3k" works as a command in every shell** | Checked at first |
| **Create a desktop shortcut** | Not checked at first |
| Start the program, on the last page | Starts Terminal 3000 when Setup closes |

If you choose a folder of your own, choose one that other users cannot write to. A library put beside the program is [loaded by it](console-host.md#where-the-files-go).

### What is installed

The folder of the program holds:

- `t3k.exe`,
- `LICENSE.txt`, `THIRD-PARTY-LICENSES.txt` and `THIRD-PARTY-NOTICES.md`,
- `conpty.dll` and `OpenConsole.exe`, the [newer console host](console-host.md), in an installer from the releases page,
- the uninstaller.

Setup also adds:

- a **Terminal 3000** shortcut in the Start menu, and on the desktop if you asked for it. A shortcut starts in your user folder (`%USERPROFILE%`),
- an entry in the list of installed apps of Windows,
- with the PATH box checked, the folder of the program to your `PATH`, or to the `PATH` of the computer in an installation for all users.

Setup does not add the [hooks of Claude Code](claude-code-alerts.md#installing-the-hooks).

### PATH

Setup adds the folder at the end of `PATH`, and only if it is not there yet. In an installation for all users, it adds only a folder in Program Files to the `PATH` of the computer. A shell or program that was already open keeps the old `PATH`, so open it again. If a pane does not find `t3k`, close Terminal 3000, all its windows, and start it from the Start menu.

If the folder cannot be added, a message says so:

| Message ends in | What to do |
|---|---|
| `PATH cannot hold a folder with ";" in its name.` | Install into another folder |
| `for all users, only a folder in Program Files is added, because other users may be able to write to this one.` | Install into a folder in Program Files, or go without the `PATH` entry |
| `the PATH in the registry is not text.` | Setup leaves `PATH` as it is. Repair it, then add the folder yourself |
| `the registry could not be written.` | Add the folder to `PATH` yourself |

An installation [without questions](#install-without-questions) with `/SUPPRESSMSGBOXES` does not show these messages.

An installer from the releases page puts `conpty.dll` in that folder. With the folder on `PATH`, another program that looks for `conpty.dll` by name alone, and has no copy of its own, can find and load this one.

## Upgrade

Download the newer installer and run it. There is no need to uninstall first.

If Terminal 3000 is running from the installation folder, Setup names it and offers to close it. Closing it ends its shells and what runs in them, and Setup does not start it again. So finish your work first.

Clearing the PATH box in an upgrade does not remove a folder that was added to `PATH` before.

## Install without questions

In the folder with the installer, for example:

```powershell
.\terminal3000-<version>-x64-setup.exe /VERYSILENT /SUPPRESSMSGBOXES /CURRENTUSER /DIR="C:\Tools\Terminal 3000" /TASKS=path
```

| Switch | Meaning |
|---|---|
| `/VERYSILENT` | Shows no wizard and no progress window |
| `/SUPPRESSMSGBOXES` | Shows no message boxes |
| `/CURRENTUSER` | Installs for you only |
| `/DIR=<folder>` | The folder to install into |
| `/TASKS=path` | Adds the folder to `PATH`, without a desktop shortcut |
| `/TASKS=` | Chooses neither of the two boxes |

The program is not started at the end.

**Close Terminal 3000 before you upgrade this way.** Without questions, Setup tries to close a running one by itself, which ends its shells.

## Uninstall

1. If you added the [hooks of Claude Code](claude-code-alerts.md#installing-the-hooks) in WSL, remove them first, while the program is still there. The uninstaller does not touch a WSL distribution. Run this for each such distribution, with its name in place of `Ubuntu`:

   ```powershell
   t3k hooks uninstall --wsl Ubuntu --this-program --apply
   ```

   [`--this-program`](command-line.md#hooks) removes only the hooks that run the `t3k.exe` you start, so `t3k` here must be the installed one.

   Without `--apply` you only see the change. If `t3k` is not found, write the full path, for an installation for you in the default folder `& "$env:LOCALAPPDATA\Programs\Terminal 3000\t3k.exe" hooks uninstall --wsl Ubuntu --this-program --apply`.
2. Close Terminal 3000, all its windows.
3. Uninstall **Terminal 3000** from the list of installed apps in the Windows settings.

If the program still runs, the uninstaller says `Terminal 3000 is running. Close all its windows, then choose Retry.` With **Cancel**, nothing is removed.

### Hooks of Claude Code on Windows

The uninstaller offers to remove these itself, so you do not have to do it before. After you confirm the uninstall, and before any file is removed, it looks in the settings file of Claude Code on Windows, the one [`t3k hooks uninstall`](command-line.md#hooks) works on. If the file holds hooks that run the installation being removed, it asks:

```
The settings file of Claude Code holds hooks that run this installation of Terminal 3000:
<path of the settings file>

Remove them from that file? A backup of the file is kept. Hooks in a WSL distribution are not touched.
```

| Answer | What happens |
|---|---|
| **Yes** | The hooks are removed, as with `t3k hooks uninstall --this-program --apply` from the installed program, and a [backup](claude-code-alerts.md#the-backup) of the file is kept. If that fails, a message says why, and the uninstall goes on. If another program wrote the file at the last moment, a message says so: that change is only in the backup |
| **No** | The file is left as it is |

- If the file does not exist or holds no such hooks, nothing is asked or written.
- If the file cannot be checked, for example because it is not plain JSON, nothing is asked, the file is left alone, and the uninstall goes on.
- Hooks that run another copy of the program, such as one you built or another installation, are neither asked about nor removed. The [paths are compared as text](command-line.md#hooks), so a hook written with another spelling of the folder counts as another copy.
- Hooks that you added with `--wsl` stay, also in a settings file that WSL shares with Windows: they name the program by its path in WSL.
- In an installation for all users, only the settings file of the account that the uninstaller runs as is looked at. Every other user removes their own hooks before the program is uninstalled, in the default folder with `& "$env:ProgramFiles\Terminal 3000\t3k.exe" hooks uninstall --this-program --apply`.

### Uninstall without questions

From the installation folder, run:

```powershell
.\unins000.exe /VERYSILENT /SUPPRESSMSGBOXES /NORESTART
```

Hooks in the settings file on Windows that run this installation are removed without a question. If Terminal 3000 runs, nothing is removed and the exit code is 1.

The uninstaller removes the files it installed and the shortcuts. It removes the `PATH` entry of the folder only if Setup added it. A folder that was on `PATH` before you installed stays there.

### What stays

| What | Where |
|---|---|
| Your [settings](settings.md), the [layouts](layouts.md#where-layouts-live) saved by name and the [saved session](session.md) with its copies | `%APPDATA%\terminal3000` |
| The [log files](troubleshooting.md#log-files), and a start-up file written for [zsh in WSL](settings.md#zsh-in-wsl) | `%LOCALAPPDATA%\terminal3000` |
| Hooks of Claude Code that run another copy of the program, hooks in WSL that you did not remove, hooks on Windows that were not removed, and the [backups](claude-code-alerts.md#the-backup) of the settings files | With the settings files of Claude Code |
| Files that you put into the installation folder yourself | The installation folder |

Delete the two `terminal3000` folders yourself if you do not want to keep them. In an installation for all users, each user has their own.

Hooks of the removed installation that are still there name a file that is not there. To remove them, install the program again and run `t3k hooks uninstall --apply`, with `--wsl` for WSL, or remove the entries [by hand](claude-code-alerts.md#what-is-added). Without `--this-program`, this also removes the hooks of other copies.

## Coming from a copy you built

[Hooks of Claude Code](claude-code-alerts.md#installing-the-hooks) keep the path of the `t3k.exe` that added them. Run `hooks install --apply` again with the installed program, and again with `--wsl` for WSL:

```powershell
& "$env:LOCALAPPDATA\Programs\Terminal 3000\t3k.exe" hooks install --apply
```

Hooks that you do not move in this way keep running your built copy, and [uninstalling](#hooks-of-claude-code-on-windows) the installed program leaves them.

## Build the installer yourself

You need what a [build](getting-started.md#build-it) needs, and [Inno Setup 6](https://jrsoftware.org/isinfo.php). In PowerShell, in the folder with the source, run:

```powershell
cargo build --release --locked
powershell -ExecutionPolicy Bypass -File scripts\build-installer.ps1
```

The installer is written to `target\installer` as `terminal3000-<version>-x64-setup.exe`. When it has finished, the script shows the name, the version, the path of the installer and its SHA-256. It does not bring the console host files unless you ask with `-ConsoleHost`.

| Option | Meaning |
|---|---|
| `-ConsoleHost` | Also installs `conpty.dll` and `OpenConsole.exe`, which [`get-conpty.ps1`](console-host.md#get-them-with-the-script) downloads and checks |
| `-ConsoleHostPackage <file>` | The same, from a package file that you have downloaded already |
| `-Version <version>` | The version you expect. If the source has another one, nothing is built |
| `-Source <folder>` | The folder of the built `t3k.exe`. By default `target\release` |
| `-Output <folder>` | Where the installer is written, by default `target\installer`. The script empties its subfolder `stage` |
| `-Compiler <file>` | The path of `ISCC.exe` of Inno Setup. Without it, the script looks on `PATH` and in the usual folders |
| `-Define NAME=VALUE` | More definitions for `installer\t3k.iss` |

The messages you are most likely to see:

| Message contains | What to do |
|---|---|
| `is not there; build it first with` | Build the program first |
| `build it again` | The built program is not of the version in the source. Build it again |
| `needs the Visual C++ runtime` | The program was built without the settings of the source folder. Run the `cargo build` command above in that folder |
| `ISCC.exe of Inno Setup 6 was not found` | Install Inno Setup 6, or give `-Compiler` |
| `is expected, but Cargo.toml has` | `-Version` does not match the source |
