# Settings

This page tells you where the settings file is, what you can put in it and how to change shortcuts.

## The file

The file is `%APPDATA%\terminal3000\settings.json`. You do not need one: without it, the defaults are used.

[Layouts](layouts.md) that you save by name are kept beside it, in the `layouts` folder. With [`restore_session`](session.md) on, the saved session is beside it too, in `session.json`, with any [copies made of it](session.md#a-copy-before-a-shell-is-replaced).

To open it, choose **File > Open settings**. If there is no file, it is first created with [a few basic settings](#the-file-that-is-created). It opens in the program Windows uses to edit or open `.json` files, or in Notepad if neither works.

Terminal 3000 reads the file when it starts, and again when you choose **File > Reload settings**. It does not notice on its own that you have saved the file. Neither command has a shortcut unless you [give it one](#shortcuts).

### The file that is created

```json
{
  "version": 1,
  "shell": null,
  "profiles": {},
  "scrollback": 5000,
  "tab_bar": "always"
}
```

The other settings have their defaults until you add them. The file lists no shortcuts, so the default shortcuts stay in force. A file that exists is never written over.

## What you can set

```json
{
  "version": 1,
  "shell": "project-a",
  "profiles": {
    "project-a": { "program": "C:\\Windows\\System32\\wsl.exe", "args": ["-d", "Ubuntu-22.04", "--cd", "~"] }
  },
  "scrollback": 10000,
  "tab_bar": "auto",
  "shortcuts": {
    "tab.new": ["Ctrl+Shift+T", "Ctrl+Shift+Y"],
    "pane.zoom": []
  }
}
```

The file is JSON, saved as UTF-8. You can leave out any key, and it then has its default. In a path, write every `\` twice.

### Comments

You can write comments in the file, and so switch a setting off without deleting it:

```jsonc
{
  "version": 1,
  // "shell": "pwsh",
  "scrollback": 10000,
  /* Colours I am trying out:
  "colors": { "background": "#000000" },
  */
  "tab_bar": "auto",
}
```

- `//` starts a comment that runs to the end of the line.
- `/*` starts a comment that ends at the next `*/`, also lines later. Such comments cannot be put inside one another.
- One comma may follow the last item of an object or a list, so you can comment out the last line.
- Inside a text in quotes nothing is a comment: `"http://example.com"` stays as it is.

Nothing else is added to JSON: single quotes and keys without quotes are refused.

A setting that you comment out counts as left out, also after **File > Reload settings**: it has its default again. A file that holds nothing but comments counts as empty at start, and you get the defaults without a message. A reload refuses such a file, with a message, and the settings you had stay. Comments count towards the size limit of 1 MiB. Terminal 3000 never writes over a settings file that exists, so your comments stay.

### `shell`

What the first pane, every new tab and every new window run. It can be:

- `null`, the default: Windows PowerShell.
- The name of a profile, as a string, for example `"pwsh"`: a [built-in profile](#built-in-profiles) or one of [your own](#profiles).
- An object with `program` and, if you need them, `args`, a list of strings.

`program` must be a full path, and not a batch file (`.bat` or `.cmd`). If it cannot be started, the pane says why. A program that never connects to the terminal, as one that only opens its own window, is ended by force when its pane is closed.

If `shell` is wrong, for example a name that no profile has, Windows PowerShell is used, and the problem is reported as described in [If the file has a mistake](#if-the-file-has-a-mistake).

A change to `shell` or `profiles` takes effect for tabs and windows you open after reloading. Panes that are already open keep their program, and a split still runs the same shell as the pane you split. If that pane runs a program instead of a shell, the split runs the new default shell.

### Built-in profiles

| Name | Program | Arguments |
|---|---|---|
| `powershell` | Windows PowerShell, `powershell.exe` | `-NoLogo` |
| `pwsh` | PowerShell 7, `pwsh.exe` | `-NoLogo` |
| `cmd` | Command Prompt, `cmd.exe` | none |
| `wsl` | `wsl.exe`, which starts your default WSL distribution | none |
| `wsl:<distribution>`, for example `wsl:Ubuntu-22.04` | `wsl.exe` | `-d` and the name of the distribution |

`powershell`, `cmd` and `wsl` are taken from the folders of Windows. A distribution name after `wsl:` is 1 to 64 characters: the letters `A` to `Z` in either case, digits, `.`, `_` and `-`, and it starts with a letter or a digit. Profile names are case sensitive.

`pwsh` is looked for in two places, in this order:

1. `%ProgramFiles%\PowerShell\7\pwsh.exe`, where the installer of PowerShell 7 puts it,
2. `%LOCALAPPDATA%\Microsoft\WindowsApps\Microsoft.PowerShell_8wekyb3d8bbwe\pwsh.exe`, the alias of the Microsoft Store package.

The `PATH` is not searched. If `shell` is `"pwsh"` and the file is in neither place, Windows PowerShell is used instead, and the bottom row says:

```
settings.json: shell: pwsh.exe was not found in C:\Program Files\PowerShell\7 or as a Store app; using the default shell
```

If the file has other problems too, the bottom row shows this line, because it changes what runs; the other problems are in `error.log`. Only when the whole file is refused on a reload does the row say that instead, since then nothing changes. After installing PowerShell 7, reload the settings.

A preview build, a zip you unpacked in another folder or any other install is not found this way. Define a profile of your own with the full path of its `pwsh.exe`. Called `pwsh`, it replaces the built-in one:

```json
{
  "shell": "pwsh",
  "profiles": {
    "pwsh": { "program": "D:\\tools\\pwsh\\pwsh.exe", "args": ["-NoLogo"] }
  }
}
```

### `profiles`

Your own shell profiles, by name. The panes of a [layout](layouts.md) can name them. The key is optional. Each profile is an object with `program` and, if you need them, `args`, with the same rules as for [`shell`](#shell):

```json
{
  "shell": "project-a",
  "profiles": {
    "project-a": { "program": "C:\\Windows\\System32\\cmd.exe", "args": [] }
  }
}
```

- A name is 1 to 64 characters: letters, digits, spaces, `_`, `-` and `.`. Names starting with `wsl:` are built in, so you cannot use them.
- A profile with the name of a built-in one, such as `pwsh` or `cmd`, replaces it. This does not change what `"shell": null` runs.
- A profile with anything wrong in it, such as a bad name, a `program` that is not a full path or an unknown key, is left out and reported as a problem. The other profiles are kept. If it had the name of a built-in profile, that name means the built-in one again.

### Other settings

| Key | Values | Default | What it does |
|---|---|---|---|
| `version` | `1` | `1` | The version of the file format |
| `scrollback` | A whole number from 0 to 100000 | `5000` | Lines of history each pane keeps. Applies to panes opened after reloading |
| `font_size` | A whole number from 6 to 72 | `11` | The size of the text in the panes, in points, see [Text size](mouse-and-scrolling.md#text-size) |
| `font_family` | The name of a font, or `null` | `null` | The font of the text in the panes, see [`font_family`](#font_family) |
| `colors` | An object | The colours in [`colors`](#colors) | The colours of the panes |
| `tab_bar` | `"always"`, `"auto"` | `"always"` | `"auto"` shows the tab bar only when there is more than one tab, and while you [type the name](getting-started.md#names) of a tab |
| `pane_header` | `"auto"`, `"always"`, `"never"` | `"auto"` | When panes have headers. `"auto"` means in a tab with more than one pane, for a single pane that has a [name](getting-started.md#names), and while you type one. A tab that [types in all its panes](getting-started.md#type-in-all-panes) has headers whatever you choose. With `"never"` panes cannot be renamed |
| `menu_bar` | `true`, `false` | `true` | Whether the menu bar is shown |
| `shell_integration` | `true`, `false` | `true` | Whether a known shell is set up to report its current folder, see [Shell integration](#shell-integration). Applies to panes opened after reloading |
| `kitty_keyboard` | `true`, `false` | `false` | Whether programs may turn on the [kitty keyboard protocol](#kitty-keyboard-protocol). Applies to panes opened after reloading |
| `restore_session` | `true`, `false` | `false` | Whether what you have open is saved and [opened again at the next start](session.md). After a reload, saving follows the new value at once, and restoring at the next start, except in a [run without a session](session.md#runs-without-a-session). A wrong value is reported as `restore_session: expected true or false; using false` |
| `confirm_close` | `"alive"`, `"never"` | `"alive"` | `"alive"` [asks before closing](getting-started.md#closing) something in which a program still runs or files are being copied or sent. `"never"` closes at once and cancels such a copy or send |
| `close_on_exit` | `"never"`, `"success"` | `"never"` | `"success"` closes a pane by itself when its program ends with exit code 0 after running for at least 3 seconds, see [When the shell ends](troubleshooting.md#when-the-shell-ends). Applies to programs that end after reloading |

`font_size`, `font_family`, `colors`, `tab_bar`, `pane_header`, `menu_bar`, `confirm_close` and `shortcuts` take effect as soon as you reload, in every window and tab. A key that you remove has its default again. A [zoom](mouse-and-scrolling.md#text-size) you have made stays on top of the new `font_size`. With another font or size, a window keeps its size, and its panes get other numbers of columns and rows.

A `font_size` with a fraction, such as `14.0`, of another type or out of range is reported as `font_size: expected a whole number from 6 to 72; using 11`.

If you hide the menu bar, the [menu button](getting-started.md#the-menu) on the tab bar and `Ctrl+Shift+F10` still open the menus. If the tab bar is hidden too, only the shortcut does. If you also remove that shortcut, give `settings.open` or `settings.reload` a shortcut of its own, or edit the file yourself and restart.

### `font_family`

The font of the text in the panes: the name of an installed font family, for all panes. `null`, the default, means Cascadia Mono, or Consolas where Cascadia Mono is not installed.

```json
{
  "font_family": "Courier New"
}
```

- Capital and small letters count as the same. The name can have up to 128 bytes.
- The font must have a fixed width: it has all the letters, digits, signs and the space of plain ASCII, and all of them are equally wide.
- Bold and italic text use the same family.
- A character that the font lacks is shown in another font, as before. Box drawing characters, block characters and the [Powerline characters](getting-started.md#fonts-and-prompt-symbols) are drawn by Terminal 3000 itself, whatever the font.
- There are no ligatures.
- The tab bar and the pane headers keep their own font.

A font that cannot be used is reported as a problem, and the default font is used, also on a reload:

| Message | Meaning |
|---|---|
| `font_family: expected the name of an installed font, or null; using the default font` | The value is not a string or `null`, is empty, is too long or has control characters |
| `font_family: "X" is not installed; using the default font` | No installed font family has this name |
| `font_family: "X" is not a monospaced font; using the default font` | The font does not have a fixed width |

Rarer messages say that the font `has measures that no cell can be made of`, `cannot be loaded` or `cannot be looked for`. If the chosen font stops being usable while Terminal 3000 runs, the bottom row of the focused pane says `the font of the panes cannot be used: ...`, and the default font is used.

### `colors`

The colours of the panes, for all panes. `colors` is an object. Each key is optional, and each value is a colour written as `"#rrggbb"`.

| Key | Default | What it colours |
|---|---|---|
| `foreground` | `#cccccc` | Text without a colour of its own |
| `background` | `#0c0c0c` | The background of a pane |
| `cursor` | As `foreground` | The cursor |
| `selection_foreground` | Not set | Selected text |
| `selection_background` | Not set | Behind selected text |
| `black` | `#0c0c0c` | This and the keys below are the 16 ANSI colours that programs use |
| `red` | `#c50f1f` | |
| `green` | `#13a10e` | |
| `yellow` | `#c19c00` | |
| `blue` | `#0037da` | |
| `magenta` | `#881798` | |
| `cyan` | `#3a96dd` | |
| `white` | `#cccccc` | |
| `bright_black` | `#767676` | |
| `bright_red` | `#e74856` | |
| `bright_green` | `#16c60c` | |
| `bright_yellow` | `#f9f1a5` | |
| `bright_blue` | `#3b78ff` | |
| `bright_magenta` | `#b4009e` | |
| `bright_cyan` | `#61d6d6` | |
| `bright_white` | `#f2f2f2` | |

**Selected text.** With neither selection colour, a selected cell swaps its text and background colours. With only `selection_background`, the selected text is black or white, whichever reads better on it. With only `selection_foreground`, the background of the selection is a grey that stands apart from that text and from the background of the pane.

**What the colours do not change.**

- The tab bar, the pane headers, the menus, the [search bar](searching.md) and its highlights, the messages and questions over a pane, the address shown for a [link](mouse-and-scrolling.md#links) and the zones shown while you [drag files](dropping-files.md).
- The other colours that programs can pick: numbers 16 to 255 of the 256 colours, and colours given as RGB values.
- A colour that a program has set itself stays over your setting. When the program resets it, your colour is back.

A [colour of a pane](getting-started.md#colours) is mixed lightly into your `background`. In a pane with a light background, dim text is paler; in a dark one it is darker.

**A light scheme.** Set the 16 ANSI colours too. With only a light `background`, the default text is hard to read, and so are some default colours, such as `white` and `bright_yellow`. Terminal 3000 does not check the contrast of your colours. For example:

```json
{
  "colors": {
    "foreground": "#222222",
    "background": "#fafafa",
    "selection_background": "#cfe0ff",
    "black": "#222222",
    "red": "#b3261e",
    "green": "#1e6b2a",
    "yellow": "#7a5b00",
    "blue": "#1449b8",
    "magenta": "#7b1f7a",
    "cyan": "#0b6670",
    "white": "#5c5c5c",
    "bright_black": "#6e6e6e",
    "bright_red": "#c4372d",
    "bright_green": "#267a34",
    "bright_yellow": "#8a6800",
    "bright_blue": "#2159d1",
    "bright_magenta": "#93308f",
    "bright_cyan": "#0f7480",
    "bright_white": "#3a3a3a"
  }
}
```

Here `white` and `bright_white` are dark, so that text written in them can be read. A program that uses one of them as a background gets a dark one.

A mistake costs only what it is in:

| Message | Meaning |
|---|---|
| `colors: expected an object of color names and "#rrggbb"; using the defaults` | `colors` is not an object |
| `colors.<key>: expected a color as "#rrggbb"; using the default` | The value of that key is something else, such as a colour name |
| `colors.<key>: unknown key, ignored` | There is no colour of that name |

### `alerts`

These settings govern how Terminal 3000 shows that a pane needs your attention. See [Claude Code alerts](claude-code-alerts.md). All take effect when you reload: `blink` at once, `wait_marker` for turns that end after that, `flash_taskbar` for alerts that start after that.

`alerts` is an object. All of its keys are optional.

| Key | Values | Default | What it does |
|---|---|---|---|
| `blink` | `true`, `false` | `true` | Whether a tab that needs your attention alternates between two looks, every 600 ms. With `false` it keeps the first of the two looks |
| `wait_marker` | One line of text, at most 128 bytes, or `""` | `"[CZEKAM]"` | The line a Claude Code session writes as the last non-empty line of its answer to say that it waits for you. `""` means no marker |
| `flash_taskbar` | `true`, `false` | `true` | Whether the [taskbar button](claude-code-alerts.md#the-taskbar-button) of a window that is not in front flashes when a pane in it starts to wait or fails |

The line must be the marker and nothing else. Spaces around it do not count, and neither do `*`, `_` and backticks around it. A marker inside a code block does not count.

```json
{
  "alerts": {
    "blink": false,
    "wait_marker": "[WAIT]",
    "flash_taskbar": false
  }
}
```

A wrong value of one key leaves that key at its default and keeps the others. An unknown key in `alerts` is ignored. If `alerts` is not an object, all keys have their defaults. A wrong value and an `alerts` that is not an object are reported as described in [If the file has a mistake](#if-the-file-has-a-mistake). For example:

```
alerts.flash_taskbar: expected true or false; using true
alerts: expected an object with "blink", "wait_marker" and "flash_taskbar"; using the defaults
```

## Kitty keyboard protocol

With `kitty_keyboard` set to `true`, a program in a pane can ask for the kitty keyboard protocol and then tell apart keys that otherwise look alike, such as `Shift+Enter` and `Enter`. [Keyboard](keyboard.md#kitty-keyboard-protocol) says what changes, and why the setting is off by default.

Turn it on if a program you use needs to tell such keys apart. With `false`, keys are sent as usual, and a program's request for the protocol has no effect.

```json
{
  "kitty_keyboard": true
}
```

The setting applies to panes opened after you reload. A pane that is already open keeps what it was opened with, so open a new one.

A wrong value is reported as `kitty_keyboard: expected true or false; using false`, see [If the file has a mistake](#if-the-file-has-a-mistake).

## Shell integration

With shell integration, Terminal 3000 learns which folder the shell in each pane is in. When it starts a shell it knows, it adds a small hook. The shell then sends escape sequences that the terminal reads, each time it shows a prompt. The terminal does not change any of your files.

A split, a grid, a new tab and a new window start in that folder, see [Where a new tab or pane starts](getting-started.md#where-a-new-tab-or-pane-starts). The folder followed is the one that the shell, or any other program writing to the pane, reported. (A [command](command-line.md#where-the-new-pane-starts) can start its new pane in the folder you typed it in, with or without shell integration.)

### Which shells get it

A shell is known by the file name of its program, whether it comes from a built-in profile or your own.

| Program | What is added | When nothing is added |
|---|---|---|
| `powershell.exe`, `pwsh.exe` | The arguments `-NoExit -Command` with a short script. It runs after your profile and calls the prompt you had | When `args` has anything but the switches listed below |
| `cmd.exe` | The `PROMPT` environment variable. Your own `PROMPT`, or `$P$G` if you have none, stays inside it | When the arguments tell it to run a command and end: `/c`, or the old form `/r` |
| `wsl.exe` that starts your default shell | For bash, the `PROMPT_COMMAND` and `PS0` environment variables. For zsh, `ZDOTDIR`, see [zsh in WSL](#zsh-in-wsl). All are passed into WSL with `WSLENV`, and what `WSLENV` already lists is kept | When `args` has anything but what is listed below, or Windows already has a `PROMPT_COMMAND` or `PS0` variable of your own |
| `wsl.exe` that is told to run `zsh` | `ZDOTDIR`, see [zsh in WSL](#zsh-in-wsl) | When the command is written in another way than described there |

For PowerShell, `args` may hold only these: `-NoLogo`, `-NoProfile`, `-NoExit`, `-Sta`, `-Mta`, `-ExecutionPolicy` or `-ep` with a value, and `-WindowStyle` with a value. `pwsh.exe` may also have `-Login`, and `-WorkingDirectory` or `-wd` with a value. A usual short form such as `-nop`, or `/` in place of `-`, is fine. So `-Command` or `-File`, for example, means no hook.

For `wsl.exe` to start your default shell, `args` may hold only these: `~`, and `-d`, `--distribution`, `--distribution-id`, `-u`, `--user` or `--cd`, each with a value. A command to run, with or without `-e`, means no hook, unless the command is zsh.

### zsh in WSL

A zsh in WSL reports its folder in two cases:

- `wsl.exe` starts your default shell, as above, and that shell is zsh.
- `args` tell `wsl.exe` to run zsh: `zsh`, or a Linux path that ends in `/zsh`, after `-e`, `--exec` or `--`, or with none of the three. Before it, only the options listed above. After it, only `-l`, `-i`, `-il`, `-li` and `--login`. So `["-e", "zsh", "-l"]` gets the hook, and `["-e", "zsh", "-f"]` or a script for zsh to run does not.

The hook works through `ZDOTDIR`, the variable that tells zsh where its start-up files are:

- Terminal 3000 keeps one file of its own, `%LOCALAPPDATA%\terminal3000\shell\zsh\.zshenv`. When it starts a pane that may run zsh, it writes the file if it is missing or differs, so your changes to it are overwritten.
- `ZDOTDIR` names that folder, as WSL sees it. `T3K_ZDOTDIR` holds the same, so that the value can be told from one of yours.
- zsh reads the file first. The file removes both variables and reads your `~/.zshenv`. From there zsh reads your own start-up files as usual, also when your `.zshenv` sets `ZDOTDIR`. So in your zsh `ZDOTDIR` is not set, unless your own files set it.
- Terminal 3000 writes nothing inside the distribution or in your home folder.

If you have no zsh start-up files, zsh offers its first-run setup, as it does without Terminal 3000. In a small pane zsh skips it and shows its prompt, also as before.

A `.bashrc` that ends in `exec zsh`, in a `wsl.exe` pane that starts your default shell, keeps the hook: that zsh reports its folder.

zsh gets no hook when Windows already has a `ZDOTDIR` variable of your own, or when `shell_integration` is `false`. For a `wsl.exe` that starts your default shell, a `PROMPT_COMMAND` or `PS0` of your own in Windows leaves it out too.

If the file cannot be written, or `%LOCALAPPDATA%` is not set to a full path, the pane starts without the hook for zsh. A pane whose `args` name zsh then shows `zsh is not set up to report its folder: ...` on its bottom row. The reason is also written to [`error.log`](troubleshooting.md#log-files).

**One limit.** A `wsl.exe` that starts your default shell gets `ZDOTDIR` whatever that shell is. bash removes it before its first prompt. With another shell, such as fish or `sh`, or with a `.bashrc` that replaces `PROMPT_COMMAND` or ends in `exec fish` or `exec tmux`, it stays set. A program started from such a pane that writes zsh start-up files to `$ZDOTDIR` then writes into the folder of Terminal 3000, and a zsh started there reports its folder. To avoid this, name your shell in the `args` of a [profile](#profiles), for example `["-e", "fish", "-l"]`: such a pane gets no `ZDOTDIR` and no hook. Or set `shell_integration` to `false`, which turns shell integration off for every shell.

### Turn it off

Set `shell_integration` to `false` and reload the settings:

```json
{
  "shell_integration": false
}
```

The setting applies to panes opened after that, splits included. Panes that are already open keep what they were started with.

There is no separate setting for [where new panes start](getting-started.md#where-a-new-tab-or-pane-starts). With `shell_integration` off, Terminal 3000 does not learn the current folder from the shells it would otherwise set up. A new pane then only inherits the folder that Terminal 3000 told its source pane to start in. A shell that reports its folder on its own is still followed.

### When the folder is not followed

- In PowerShell, a `prompt` function defined later in the session replaces the hook.
- In Command Prompt, running `prompt ...` or setting `PROMPT` later replaces it.
- In bash, a `.bashrc` or a later command that assigns `PROMPT_COMMAND` without keeping the existing value replaces it.
- A zsh that you type at a prompt of zsh, or of a bash that reports the folder, does not report. The terminal keeps the folder it heard last. This is also so after `exec zsh` in a zsh pane.
- A `.zshrc` that assigns `precmd_functions` anew, instead of adding to it, removes the hook of zsh.
- With zsh as your login shell and a `.zshenv` that exports `ZDOTDIR`, the zsh started by `wsl.exe -- zsh` does not report.
- A system file of the distribution, such as `/etc/zsh/zshenv`, can get in the way. If it always sets `ZDOTDIR`, zsh does not read the file of Terminal 3000 and does not report. If it sets `ZDOTDIR` only when it is not set yet, the value of Terminal 3000 stays, and the zsh folder that the system file names is skipped. Then set it there in every case, or set `shell_integration` to `false`.
- The terminal does not add the hook to a shell that you start inside a pane, such as PowerShell from Command Prompt, or a shell on another computer through `ssh`. A `cmd` started from a `cmd` pane, or a bash started from bash in WSL, can still report, because it inherits the variable.
- A folder on a network path such as `\\server\share` is not kept. Folders inside WSL are.
- In PowerShell, bash and zsh, a folder whose path has a control character in it is not reported. The terminal forgets the folder until the shell moves to one it can report.

### Side effect in Command Prompt

Programs that you start from a `cmd` pane inherit the changed `PROMPT`. If a batch file runs with echo on and its output goes to a file, the escape sequences of the prompt are written into that file before each command. To avoid this, put `@echo off` in the batch file. Or set `shell_integration` to `false` and open a new pane.

### Variables in every pane

Every pane gets these environment variables, also when `shell_integration` is `false`. They are passed into WSL too, and from there to Windows programs that are started in WSL. This works in a pane that runs `wsl.exe` and also when you start `wsl` yourself in a pane of another shell.

For this, every pane also gets `WSLENV`, the variable of Windows that names what is passed into WSL, with these names in it. What your own `WSLENV` lists is kept. Only an entry for one of these names is replaced.

| Variable | What it holds |
|---|---|
| `T3K_PANE` | The identifier of the pane, such as `p12` |
| `T3K_INSTANCE` | A text that tells this run of Terminal 3000 from any other: its process ID and, after a `-`, its start time in hexadecimal |
| `T3K_TOKEN` | A secret of the pane. A [report of Claude Code](claude-code-alerts.md#how-the-reports-get-there) about the pane has to carry it |
| `T3K_PIPE` | Where this run of Terminal 3000 takes [commands](command-line.md). The commands typed in the pane use it, and so does `t3k` without a command: it opens a [new window](getting-started.md#starting-it-again) in this run. A process run as administrator ignores the value of a normal run, and the other way round. It is set only while Terminal 3000 can take commands |

## Shortcuts

`shortcuts` maps the name of a command to a list of shortcuts, or to one shortcut as a string.

- The list replaces the defaults of that command. To keep a default, repeat it.
- An empty list removes all shortcuts of the command.
- A command you do not name keeps its defaults.
- A command can have up to 8 shortcuts. The menu shows the first.

If you give a command a shortcut that is another command's default, your choice wins. If two of your own entries ask for the same shortcut, only one command gets it and the other is reported as a problem. If none of the shortcuts in a list can be used, the command keeps those of its defaults that are still free.

### How to write a shortcut

Any of `Ctrl`, `Alt` and `Shift`, then one key, joined with `+`, for example `Ctrl+Shift+Y`. Upper and lower case do not matter.

The keys are:

- `A` to `Z`, `0` to `9`, `F1` to `F24`
- `Backspace`, `Tab`, `Enter`, `Esc`, `Space`
- `PageUp`, `PageDown`, `Home`, `End`, `Insert`, `Delete`, `Left`, `Right`, `Up`, `Down`
- `Numpad0` to `Numpad9`, `NumpadAdd`, `NumpadSubtract`, `NumpadMultiply`, `NumpadDivide`, `NumpadDecimal`, `NumpadSeparator`
- `;` `=` `,` `-` `.` `/` `` ` `` `[` `\` `]` `'`, named by what they type on a US keyboard. `Plus` means `=`, `Minus` means `-`, and `Oem102` is the extra key of European (ISO) keyboards

### Shortcuts that are refused

| Refused | Why |
|---|---|
| `Ctrl+Alt` with a letter, digit, punctuation key, `Space` or numeric keypad key | It is how AltGr arrives, so typing such a character would run the command |
| A letter, digit, punctuation key, `Space`, keypad key, `Enter`, `Tab`, `Backspace` or `Esc` without `Ctrl` or `Alt` | You need the key for typing. `Shift` alone is not enough |
| `Alt+F4`, `Alt+Space`, `Alt+Tab`, `Alt+Esc`, `Ctrl+Esc`, `Ctrl+Shift+Esc`, `Ctrl+Alt+Delete`, `Alt` with a keypad digit, the Windows key | Windows uses them, or you need them for Alt codes |

Some shortcuts are accepted but take something away from the programs inside, for example `Ctrl+C`, `Alt+B` or an arrow key on its own. A warning about each goes to the error log.

### Command names

In this table, a word that starts with `:` replaces the part after the colon of the name before it: `:down` means `pane.split:down` in the row for splitting.

| Name | Command |
|---|---|
| `window.new`, `window.close` | New [window](getting-started.md#windows), close the window |
| `app.exit` | [Exit](getting-started.md#closing): close all windows. It has no shortcut of its own |
| `tab.new`, `tab.close`, `tab.next`, `tab.previous` | New tab, close, next, previous |
| `tab.go:1` to `tab.go:9` | Go to the tab at that place |
| `tab.broadcast` | [Type in all panes](getting-started.md#type-in-all-panes) of the tab, or stop |
| `tab.rename`, `pane.rename` | [Rename](getting-started.md#names) the tab or the pane |
| `tab.color`, `pane.color` | Open the [colours](getting-started.md#colours) of the tab or the pane |
| `tab.color:red`, `pane.color:red` | Set a colour at once: `red`, `orange`, `yellow`, `green`, `teal`, `blue`, `purple`, `pink`, `gray`, or `#rrggbb` for any other |
| `tab.color:none`, `pane.color:none` | Take the colour away |
| `pane.split:right`, `:down`, `:left`, `:up` | Split the pane |
| `pane.close`, `pane.zoom`, `pane.equalize` | Close, zoom, make sizes equal |
| `pane.focus:left`, `:right`, `:up`, `:down` | Move the focus |
| `pane.resize:left`, `:right`, `:up`, `:down` | Move a divider |
| `pane.swap:left`, `:right`, `:up`, `:down`, `pane.swap-next` | Swap panes |
| `pane.move:left`, `:right`, `:up`, `:down` | Move the pane beside its neighbour |
| `pane.move:next-tab`, `:previous-tab`, `:new-tab` | Move the pane to another tab |
| `pane.move:new-window` | Move the pane to a new window |
| `pane.move:next-window`, `:previous-window` | Move the pane to another open window |
| `pane.grid:2x2` | Split into a grid, columns by rows, each from 1 to 8 |
| `pane.assign-jump:1` to `:9`, `:none` | Give the pane a jump slot, or take it away |
| `pane.jump:1` to `pane.jump:9` | Go to the pane with that slot |
| `pane.next-waiting` | Go to the [next pane that waits](claude-code-alerts.md#next-waiting-pane) |
| `pane.dismiss-alert` | [Dismiss the alert](claude-code-alerts.md#dismiss-alert) of the pane. It has no shortcut of its own |
| `copy`, `paste` | Clipboard |
| `search` | [Find text](searching.md) in the pane |
| `scroll.page-up`, `scroll.page-down`, `scroll.top`, `scroll.bottom` | Scrolling |
| `zoom.in`, `zoom.out`, `zoom.reset` | [Text size](mouse-and-scrolling.md#text-size): larger, smaller, back to `font_size` |
| `transfer.cancel` | [Cancel copying or sending](dropping-files.md#progress-and-cancelling) of dropped files. It has no shortcut of its own |
| `drop.forget_shell` | [Ask again about the far end](dropping-files.md#remote-sessions) of a remote session. It has no shortcut of its own |
| `menu.open`, `settings.open`, `settings.reload` | The menu and the settings file |
| `help.about` | The [About window](getting-started.md#about-terminal-3000). It has no shortcut of its own |

The names are case sensitive.

## If the file has a mistake

A mistake never stops Terminal 3000.

| Mistake | What happens |
|---|---|
| The file cannot be read as a whole: a syntax error, a `/*` comment that is not closed, not UTF-8, larger than 1 MiB, or a newer `version` | At start the defaults are used. On reload the settings you had stay |
| One value or shortcut is wrong, or a key is unknown | That one is ignored or has its default. The rest is taken. For `shell` and `profiles`, see [`shell`](#shell) and [`profiles`](#profiles) |

One line on the bottom row of the focused pane, in the window you are using, says how many problems there are and describes the first. It goes away when you next press a key. For example:

```
settings.json: 1 problem: line 3, column 5: ...; using the defaults
```

A comment that is not closed is reported at the place where it opens, with the column counted in bytes:

```
settings.json: 1 problem: line 3, column 3: a comment opened with /* is not closed; using the defaults
```

After a reload the line ends with `; the previous settings stay` instead, if the whole file was refused. Every problem and warning is written to `error.log`. See [Log files](troubleshooting.md#log-files).
