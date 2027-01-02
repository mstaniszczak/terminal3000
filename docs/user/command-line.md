# Control from the command line

This page tells you how to open panes, tabs, windows and layouts, how to save a layout, and how to move the focus, with a command.

Six commands of `t3k.exe` control Terminal 3000:

| Command | What it does |
|---|---|
| [`t3k split`](#split) | Splits a pane |
| [`t3k new-tab`](#new-tab) | Opens a tab |
| [`t3k new-window`](#new-window) | Opens a window |
| [`t3k focus`](#focus) | Goes to a pane, tab or window |
| [`t3k open`](#open) | Opens the windows of a [layout](layouts.md) |
| [`t3k save-layout`](#save-layout) | Saves the open windows as a [layout](layouts.md) |

Two more commands are for [Claude Code alerts](claude-code-alerts.md): [`t3k hooks`](#hooks), which you run, and [`t3k hook`](#hook), which Claude Code runs.

You can type them yourself. Scripts and programs that run inside a pane can use them too. Only programs of your own user account can send commands.

`new-window`, `new-tab` and `open` also work when Terminal 3000 is not running: they [start it](#when-terminal-3000-is-not-running). The others need it to be running.

`t3k` without a command starts Terminal 3000, or opens a new window of the running one. `t3k --no-restore` does the same, but a Terminal 3000 that it starts has [no session](session.md#runs-without-a-session): the saved one is not opened and is left as it is.

## A first example

Type this in a pane:

```powershell
t3k split --down --name tests --run "npm test"
```

The pane is split, and the new pane below is named `tests`. Its shell starts in the folder you are in and runs `npm test`. The command prints one line:

```
{"v":1,"id":"c8124","ok":true,"window":"w1","tab":"t1","pane":"p2"}
```

In a WSL pane, write `t3k.exe`. The examples assume that the folder of `t3k.exe` is on your `PATH`. The [installer](installing.md#path) can add it; a build does not. Without that, write the full path, in PowerShell for example `& 'C:\tools\t3k.exe' split`.

## How to write options

- Write an option and its value as two words: `--size 30`, not `--size=30`.
- Give each option once.
- A value cannot start with `--`.
- Ids look like this: `p12` is a pane, `t3` a tab and `w1` a window. You get them from the answers of the commands. The id of your own pane is in [`T3K_PANE`](settings.md#variables-in-every-pane).

`t3k --help` shows all commands and options.

## split

```powershell
t3k split
t3k split --down --size 30
t3k split --pane p12 --left
```

| Option | What it does |
|---|---|
| `--right`, `--down`, `--left`, `--up` | Where the new pane goes. The default is `--right`. Give one at most |
| `--size N` | The share of the new pane in percent, a whole number from 1 to 99, without `%`. The default is 50 |
| `--pane ID` | The pane to split |

Without `--pane`, the command splits the pane you typed it in. Typed outside Terminal 3000, it splits the focused pane of the window you used last.

Without `--shell`, the new pane runs the same shell as the pane that is split. If that pane runs a program instead of a shell, the new pane runs your default shell.

`split` also takes the [pane options](#pane-options). If the panes would be too small, nothing is split.

## new-tab

```powershell
t3k new-tab --tab-name project-a --tab-color blue
t3k new-tab --window w1 --run "git status"
```

| Option | What it does |
|---|---|
| `--window ID` | The window that gets the tab. With it, Terminal 3000 must be running |
| `--tab-name TEXT` | The [name](getting-started.md#names) of the tab, up to 60 characters |
| `--tab-color COLOUR` | The [colour](getting-started.md#colours) of the tab, written as for [`--color`](#pane-options) |

Without `--window`, the tab goes to the window of the pane you typed the command in. Typed outside Terminal 3000, it goes to the window you used last. The tab is added at the end of the tab bar.

The new pane runs the shell of the [settings](settings.md#shell), unless you say otherwise. `new-tab` also takes the [pane options](#pane-options).

## new-window

```powershell
t3k new-window
t3k new-window --cwd D:\work\project-a --no-focus
```

The new window has one tab with one pane. It comes to the front. With `--no-focus` it does not: it opens behind the window you are working in, and your typing stays there. The new pane runs the shell of the settings, unless you say otherwise.

`new-window` takes the [pane options](#pane-options) and no others.

## focus

```powershell
t3k focus --pane p12
t3k focus --tab t3
t3k focus --window w1
t3k focus --jump 2
```

Give exactly one of these:

| Option | What it goes to |
|---|---|
| `--pane ID` | This pane. Its tab is shown |
| `--tab ID` | This tab |
| `--window ID` | This window |
| `--jump N` | The pane with [jump slot](getting-started.md#pane-headers-and-dividers) `N`, from 1 to 9 |

The window comes to the front, and is restored if it was minimized. If Windows does not allow it to come to the front, it flashes on the taskbar. With `--pane` or `--jump`, a zoom of another pane in that tab ends.

The answer names the window, the tab and the pane that has the focus there.

## open

```powershell
t3k open --layout project-a
t3k open --layout .\project-a.json
```

`--layout NAME|PATH` is required, and it is the only option. It takes the [name or the path](layouts.md#where-layouts-live) of a layout file. The command opens all windows of the file as new windows and brings them to the front. If anything in the layout is refused, [nothing is opened](layouts.md#when-something-is-wrong).

The answer lists the new windows, their tabs and panes, and any warnings:

```
{"v":1,"id":"c8124","ok":true,"windows":[{"window":"w2","tabs":[{"tab":"t3","panes":["p5","p6"]}]}],"warnings":[]}
```

## save-layout

```powershell
t3k save-layout project-a
t3k save-layout .\project-a.json --window w1
t3k save-layout project-a --force
```

| Option | What it does |
|---|---|
| `NAME\|PATH` | Required. The [name or the path](layouts.md#where-layouts-live) of the file to write |
| `--window ID` | Saves this window only. The default is all windows |
| `--force` | Writes over a file that is there, which also removes any [comments](layouts.md#the-file-format) you wrote in it. Without it, the command refuses |

For a name, the `layouts` folder is created if it is missing. For a path, the folder must exist. The file is first written under a temporary name beside it and then renamed.

See [what is saved](layouts.md#what-is-saved), and the cautions about [secrets and `run` lines](layouts.md#save-and-open-again).

The answer names the file and counts what is in it:

```
{"v":1,"id":"c8124","ok":true,"file":"C:\\Users\\you\\AppData\\Roaming\\terminal3000\\layouts\\project-a.json","windows":1,"tabs":2,"panes":4,"warnings":[]}
```

## hook

```
t3k hook
```

This is for the hooks of Claude Code, not for you to run. It reads the input of a hook on standard input and tells the running Terminal 3000 what happened in its pane. It prints nothing, always ends with exit code 0, does nothing outside a pane and never starts Terminal 3000. See [Claude Code alerts](claude-code-alerts.md#how-the-reports-get-there).

## hooks

```powershell
t3k hooks install
t3k hooks install --apply
t3k hooks uninstall --wsl Ubuntu --apply
t3k hooks uninstall --this-program --apply
```

`install` adds the hooks of [Claude Code alerts](claude-code-alerts.md) to the settings file of Claude Code, and `uninstall` removes them. `uninstall` removes the hooks of every copy of the program, unless you give `--this-program`.

| Option | What it does |
|---|---|
| `--apply` | Makes the change. Without it, the change is only shown and nothing is written |
| `--wsl DISTRIBUTION` | Works on the settings file in this WSL distribution |
| `--file PATH` | Works on this file. With `--wsl` it must be a full Linux path, from `/` |
| `--this-program` | Only with `uninstall`. Removes only the hooks that run the very `t3k.exe` you started, under its full path (with `--wsl`, that path as the distribution sees it). Hooks of another copy stay. With `install` it is refused: `--this-program only applies to uninstall` |

For `--this-program`, the paths are compared as text. Capital and small letters and the direction of the slashes do not matter. A hook that was written with another spelling of the path, such as a short 8.3 name, a junction or a `subst` drive, is not recognised. If the file holds only hooks of other copies, the command says that it `holds no hooks of this program` and ends with exit code 0.

Without `--file`, the file is:

| For | File |
|---|---|
| Windows | `%CLAUDE_CONFIG_DIR%\settings.json` if that variable is set, else `%USERPROFILE%\.claude\settings.json` |
| WSL | `$CLAUDE_CONFIG_DIR/settings.json` if that variable is set, else `$HOME/.claude/settings.json`, for the default user of the distribution |

For Windows, `CLAUDE_CONFIG_DIR` is the variable as the command itself gets it, from the shell you type it in. For WSL, it is the one your login shell in the distribution sets. Each call of `wsl.exe` has 30 seconds to end.

| Exit code | Meaning |
|---|---|
| 0 | Done, or the change was shown, or there was nothing to change |
| 1 | Refused or failed. The error output says why |
| 2 | The command line was not understood |

See [Installing the hooks](claude-code-alerts.md#installing-the-hooks) for what is added, the backup, and what the output can show.

## Pane options

`split`, `new-tab` and `new-window` take these options for the new pane:

| Option | What it does |
|---|---|
| `--cwd DIR` | The folder the pane starts in, see [Where the new pane starts](#where-the-new-pane-starts) |
| `--shell PROFILE` | The shell, by the name of a [profile](settings.md#built-in-profiles), such as `cmd` or `wsl:Ubuntu-22.04` |
| `--name TEXT` | The name of the pane, up to 60 characters |
| `--color COLOUR` | The colour of the pane: `red`, `orange`, `yellow`, `green`, `teal`, `blue`, `purple`, `pink`, `gray` or `'#rrggbb'` |
| `--jump N` | The jump slot, from 1 to 9. If another pane has that slot, it keeps it, and the new pane gets none |
| `--no-focus` | The new pane does not take the focus |
| `--run TEXT` | A line that is typed into the new shell first, followed by Enter |
| `--run -` | The same, with the line read from standard input |
| `-- PROGRAM ARG...` | A program that runs instead of a shell. Put it last |

### A line to run

`--run` takes one line of up to 4096 characters, without control characters such as a tab.

With `--run -` you pipe the line to the command:

```powershell
'echo "a b"' | t3k split --run -
```

The input must be one line, in UTF-8, or in UTF-16 with a byte order mark. If the line has characters outside ASCII, set `$OutputEncoding` to UTF-8 in PowerShell first.

### A program instead of a shell

Everything after `--` belongs to the program:

```powershell
t3k split --down -- ping -t localhost
```

- A name without a path, such as `ping`, is looked for on your `PATH` only. The current folder is not searched. For a file there, write `.\name.exe`.
- A name that is looked up must be an `.exe` or `.com` file.
- Batch files (`.bat`, `.cmd`) are refused. To run one, use `--run`.
- You cannot combine a program with `--run` or `--shell`.

## Where the new pane starts

1. In the folder given with `--cwd`. A relative path starts from the folder you typed the command in.
2. Without `--cwd`, where the shell's own arguments say: `--cd` or `~` of `wsl.exe`, or `-WorkingDirectory` of `pwsh`, in a [profile](settings.md#shell) for example.
3. Otherwise, in the folder you typed the command in, if the new shell can start there. In a WSL pane that is the folder of the distribution you are in, and a plain `wsl.exe` shell then starts that distribution. A WSL shell started from a folder on a drive is in `/mnt/<letter>/...`.
4. Otherwise, in the folder the running Terminal 3000 was started in. If a command [started it](#when-terminal-3000-is-not-running), that is your user profile folder.

A split, tab or window that you open with a shortcut or a menu is different: the folder of the pane it comes from [comes before the shell's arguments](getting-started.md#where-a-new-tab-or-pane-starts).

If the folder of step 3 is gone by the time the shell starts, the shell starts as in step 4, and the [bottom row](troubleshooting.md#messages-on-the-bottom-row) of the pane says why.

`--cwd` has these limits:

- A folder written as in Linux works only for a WSL shell (`wsl.exe`): `~` alone, or a full path from `/`. It is a folder of the distribution that this shell starts, and it replaces a `--cd` or `~` of the profile:

  ```powershell
  t3k split --shell wsl --cwd ~
  t3k new-tab --shell wsl --cwd /home/user/project-a
  ```

- A form such as `~/project-a` is refused. A path from `/` cannot contain `\`.
- For any other shell, `~` and `/...` are refused, for example with `"~" is only understood by a WSL shell` or `a path starting with "/" needs a WSL shell; write a path such as D:\work`.
- A WSL shell also takes `\\wsl.localhost\Ubuntu-22.04\home\...`, or a folder on a drive.
- A folder inside WSL is refused for a WSL shell of another distribution.
- A network folder such as `\\server\share` is refused. So is a relative path while you are in a network folder.
- A full path cannot contain `.` or `..`.
- The command does not check first that the folder exists. If it does not, the command still answers `"ok":true`, and the new pane [says that it failed](troubleshooting.md#a-pane-from-a-command-says-it-failed).
- For a WSL shell, a folder written as in Linux or as a `\\wsl.localhost\...` path is also checked inside the distribution before the shell starts. If it does not exist, is not a folder or cannot be entered, the pane [says that it failed](troubleshooting.md#a-pane-from-a-command-says-it-failed), and the `--run` line is not run. The check asks WSL, so the pane can take a moment longer to start. If WSL has not answered within 30 seconds, the pane fails with a message.
- Some folders are not checked inside the distribution: `~`, `/` written as a `\\wsl.localhost` path, and a folder on a drive written as a Windows path, such as `D:\work`, which is only looked at from Windows, so a drive that the distribution cannot reach is not noticed. Nor is the folder that a new pane merely takes over from the pane it is opened from: if that one is gone, the pane does not fail.

If you type a command while you are in a network folder such as `\\server\share`, the command works, but that folder is not used: without `--cwd` the new pane starts as in step 4.

## Who gets the focus

**`split`** moves the focus to the new pane only if the pane being split is the one your keys go to: the focused pane of the window you used last. Otherwise your focus stays where it is.

**`new-tab`** shows the new tab if you typed the command in the pane your keys go to. A command from any other pane adds the tab without showing it. A command from outside Terminal 3000 shows it. It does not bring the window to the front.

While you [type a name](getting-started.md#names), the new pane of `split` does not take the focus, and `new-tab` does not change the tab shown in the window you are typing in.

So a program in a background pane cannot take your typing away with `new-tab`, or with a `split` of its own pane. These can still move your focus, also when a background pane runs them:

- `new-window` without `--no-focus`
- `focus`
- `open`
- `split --pane` with the id of the pane you are typing in

**`--no-focus`** keeps the focus where it is:

| With | Effect |
|---|---|
| `split` | The focus stays. A zoomed pane stays zoomed |
| `new-tab` | The tab is added but not shown |
| `new-window` | The window opens behind the one you are working in, without taking the keyboard |

## Output and exit codes

When Terminal 3000 answers, the command prints one line of JSON on standard output. It contains only ASCII characters.

```
{"v":1,"id":"c8124","ok":true,"window":"w1","tab":"t3","pane":"p13"}
{"v":1,"id":"c8124","ok":false,"error":{"code":"no_such_pane","message":"there is no pane p99"}}
```

| Field | What it holds |
|---|---|
| `ok` | `true` if the command was carried out |
| `window`, `tab`, `pane` | With `true`, for `split`, `new-tab`, `new-window` and `focus`: the ids. For the three that open something, they are those of the new pane |
| `windows` | With `true`: for [`open`](#open), a list of the new windows with their tabs and panes. For [`save-layout`](#save-layout), the number of windows |
| `file`, `tabs`, `panes` | With `true`, for `save-layout`: the file written, and the numbers of tabs and panes |
| `warnings` | With `true`, for `open` and `save-layout`: a list of texts, often empty |
| `error` | With `false`: `code` and `message`. For what is wrong with a layout there is also `problems`, a list with `at` (the place) and `text` |
| `v`, `id` | The version of the format, and a label of the request |

After a refusal, the message is also printed on the error output, followed by the problems of a layout that the message does not already say. Warnings are printed there too, each starting with `warning:`. In PowerShell you can read the answer like this:

```powershell
$answer = t3k split --down | ConvertFrom-Json
$answer.pane
```

| Exit code | Meaning |
|---|---|
| 0 | Done |
| 1 | Refused. Nothing was done |
| 2 | The command line was not understood |
| 3 | Terminal 3000 is not running, and the command does not [start it](#when-terminal-3000-is-not-running) |
| 4 | No answer that can be trusted, or none in time. Unless the table below says that nothing was done, the command may have been carried out, so check before you run it again |

With codes 2, 3 and 4, nothing is printed on standard output. The reason is on the error output. These messages give code 4:

| Message | Meaning |
|---|---|
| `Terminal 3000 could not be started: ...` | The command tried to [start it](troubleshooting.md#terminal-3000-could-not-be-started-) and Windows did not |
| `Terminal 3000 was started and did not answer` | It was started, but [did not take the command](troubleshooting.md#terminal-3000-was-started-and-did-not-answer) |
| `the running program closed the connection; the command may have been run` | The connection was lost, and Terminal 3000 may have the command. Look before you run it again |
| `the running program closed the connection` | The connection was lost before Terminal 3000 had taken the command. Nothing was done |
| `the running program is busy` | No connection to it became free within 10 seconds. Nothing was done |
| `the running program did not answer in time; nothing was done` | It had received the command, and then was silent for about 10 seconds before it took it. Run it again |
| `the running program did not answer in time; the command may still be run` | It did not answer, and may have the command: it had taken it, or had not yet confirmed that it received it, as a program that is frozen does not. Look before you run it again |

If you end a command while it waits, for example with `Ctrl+C`, or it gives up waiting, before Terminal 3000 has taken it, it is not carried out. One that Terminal 3000 has already taken is finished.

When many commands arrive at once, they wait their turn while Terminal 3000 keeps working through those before them.

If a command starts the program and the program cannot open, the answer has `ok` set to `false`, the code `internal` and the message `Terminal 3000 could not open: ...`. The [exit code is 1](troubleshooting.md#terminal-3000-could-not-open-).

The same is true of code 1 when `open` cannot read its file (it is missing, is not a file, is over 256 KiB or is not UTF-8) or `save-layout` cannot write it (it is there already, or cannot be written). It is also true when the file has a `/*` comment that is not closed. A layout name or path that cannot be used gives code 2.

## Error codes

| `code` | Meaning |
|---|---|
| `bad_request` | Something in the request cannot be used, for example the folder |
| `unknown_shell` | No profile has the name given to `--shell`, or its program was not found. For `open`: the program of a profile was not found |
| `bad_layout` | For `open`: the [layout is not valid](layouts.md#when-something-is-wrong), for example it names an unknown profile, or a pane cannot be started. For `save-layout`: what is open cannot be written as a layout |
| `no_such_pane` | There is no such pane, or no pane in that jump slot |
| `no_such_tab` | There is no such tab |
| `no_such_window` | There is no such window |
| `no_room` | The pane is too small to split like that, or the panes of a layout do not fit its windows |
| `limit` | There are too many panes. A tab holds 64, all windows together 256. For `save-layout` also: more than 64 windows, or splits nested more than 48 deep |
| `busy` | Terminal 3000 could not take the command in time. It was [not carried out](troubleshooting.md#busy) |
| `closing` | Terminal 3000 is closing |
| `internal` | Terminal 3000 failed to carry the command out |

## More than one running program

Terminal 3000 runs as one program. [Starting `t3k` again](getting-started.md#starting-it-again) opens a window in it. It is one program for each user and each Windows sign-in session, and a Terminal 3000 started as administrator is separate from a normal one. So a command typed in a normal window does not reach the one that runs as administrator, and a normal `t3k` does not open a window in it.

In rare cases a second program runs beside the first:

- The first one did not take a new start: it made no progress for about 10 seconds, for example because a menu stayed open. It answered `busy`, or had confirmed that it received the start and then fell silent. The new start then runs on its own, and the first one does not open a window for it as well. A first one that is working through many starts is waited for, so their windows normally all open in it.
- The new start could not reach or trust what holds the place where commands arrive. The new program then says [`control commands do not work: ...`](troubleshooting.md#control-commands-do-not-work-).

No second program starts if the first one does not even confirm that it received a new start, for example because it is frozen. The same is true if it had already taken the start and then stopped making progress, for example because a menu was opened just then. The new start [shows an error](troubleshooting.md#the-terminal-does-not-start) instead, since the first one may still open the window.

Every pane has the variable [`T3K_PIPE`](settings.md#variables-in-every-pane). Commands, and `t3k` without a command, use it. So what you type in a pane reaches the program that pane belongs to. It is ignored if it names a program of the other kind, administrator or normal, or a second program that has ended. Then the usual program of your account is used, or started if the command can do that. A command typed elsewhere reaches the program that was started first. After that one is closed, a second program that was already running still cannot be reached from outside its panes.

## Quoting in PowerShell

Windows PowerShell 5.1 changes some arguments before `t3k` gets them.

| Problem | Write it this way |
|---|---|
| A quoted folder that ends in `\` takes the rest of the line with it: `--cwd 'D:\my project\'` | Leave out the last `\`: `--cwd 'D:\my project'` |
| A line with `"` arrives in pieces: `--run 'echo "a b"'` | Pipe it: `'echo "a b"' \| t3k split --run -` |
| An empty value is dropped: `--name ''` | Leave the option out |
| `#` starts a comment: `--color #ff0000` | Quote it: `--color '#ff0000'` |

## When Terminal 3000 is not running

| Command | What happens |
|---|---|
| `t3k new-window` | Starts Terminal 3000. The window you ask for is its only window |
| `t3k new-tab` without `--window` | Starts Terminal 3000 with one window that holds the tab you ask for |
| `t3k open --layout ...` | Starts Terminal 3000 with the windows of the layout |
| `t3k new-tab --window ID`, `split`, `focus`, `save-layout` | Nothing is started. The command says `Terminal 3000 is not running` and ends with exit code 3 |

- No extra window with a default pane is opened.
- The program has [no session](session.md#runs-without-a-session): the saved one is not restored and is left as it is.
- The answer and the exit code are the same as with a running Terminal 3000.
- With `--no-focus`, the window opens without taking the keyboard from the window you are working in.
- If the command is refused, for example because of an unknown shell or a layout with a mistake, nothing stays running. The exit code is 1.
- The started program runs on its own. The command returns, and closing the terminal you typed it in does not close Terminal 3000. A tool that ends every program started from it can still end it.
