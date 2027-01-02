# Layouts

This page tells you how to save your windows, tabs and panes to a file, how to open them again, and what such a file can hold.

To have what you had open back at the next start without saving it yourself, see [Restoring the session](session.md).

A layout is a JSON file. It says which windows, tabs and panes to open. Each pane can have its own folder, shell and first command.

## Save and open again

Arrange your windows. Then type this in a pane:

```powershell
t3k save-layout project-a
```

Later, open the same arrangement again:

```powershell
t3k open --layout project-a
```

`open` always adds new windows. The windows you have stay as they are. If Terminal 3000 is not running, `open` [starts it](command-line.md#when-terminal-3000-is-not-running); `save-layout` needs it running. See [`open`](command-line.md#open) and [`save-layout`](command-line.md#save-layout) for the options and the answers.

**Cautions**

- `save-layout --force` replaces the whole file, so comments you wrote in it are lost. A file that `save-layout` writes has no comments.
- `save-layout` writes program arguments and `run` lines into the file as plain text. Look through a layout before you share it. If you save layouts, do not start panes with secrets on the command line.
- A saved pane gets its current folder and also the `run` line it was started with. So a `run` line with a relative `cd` is applied again, from the new folder.
- Opening a layout runs the programs and `run` lines in it. It can start any program your account can. Open only layouts you trust.

## Where layouts live

You can give a layout by name or by path.

| You write | What it means |
|---|---|
| A name, such as `project-a` | The file `%APPDATA%\terminal3000\layouts\project-a.json` |
| A value with `\`, `/` or `:`, or ending in `.json` | A path. A relative path starts from the folder you typed the command in |

So `project-a.json` is a file in your current folder, not the layout named `project-a`.

A name has up to 64 characters: letters, digits, spaces, `_`, `-` and `.`. It cannot end in a dot or a space. Names that Windows keeps for devices, such as `con`, `nul` or `com1`, are refused, also with an extension. A path cannot end in a dot, a space, `\` or `/`.

## An example

```json
{
  "version": 1,
  "windows": [{
    "size": { "columns": 160, "rows": 40 },
    "tabs": [
      {
        "name": "project-a",
        "color": "blue",
        "root": {
          "split": "row",
          "children": [
            { "size": 2, "name": "main", "jump": 1, "cwd": "D:\\work\\project-a", "run": "git status" },
            {
              "split": "column",
              "children": [
                { "cwd": "D:\\work\\project-a", "run": "npm run dev" },
                { "shell": "wsl", "cwd": "/home/user/project-a", "focus": true }
              ]
            }
          ]
        }
      },
      {
        "name": "tools",
        "root": { "shell": "cmd", "cwd": "D:\\work\\project-a" }
      }
    ]
  }]
}
```

This opens one window with two tabs. The first tab has a pane on the left that is twice as wide as the right side. The right side holds two panes, one above the other.

## The file format

- The file is JSON. In a path, write every `\` twice.
- It may hold `//` and `/* */` comments, and one comma after the last item of an object or a list, by the [same rules as the settings file](settings.md#comments). Comments count towards the size limit.
- Save it as UTF-8, with or without a byte order mark. In Windows PowerShell 5.1, `>` and `Out-File` write UTF-16 by default, which is refused.
- The file can be at most 256 KiB.
- An unknown key, or a key written twice in one object, is an error.

The top of the file has two keys, and you need both.

| Key | Value |
|---|---|
| `version` | `1` |
| `windows` | A list of 1 to 64 windows |

### Window

| Key | Value | Default |
|---|---|---|
| `tabs` | A list of 1 or more tabs. Required | |
| `size` | `{ "columns": N, "rows": N }`, both of them. Columns from 20 to 1000, rows from 5 to 500 | 120 by 30 |
| `maximized` | `true` or `false` | `false` |
| `active_tab` | The tab that is shown, counted from 1 | `1` |

### Tab

| Key | Value | Default |
|---|---|---|
| `root` | A pane or a split. Required. It has no `size` | |
| `name` | The [name](getting-started.md#names) of the tab, up to 60 characters, not blank | No name |
| `color` | A [colour](getting-started.md#colours): `red`, `orange`, `yellow`, `green`, `teal`, `blue`, `purple`, `pink`, `gray` or `"#rrggbb"` | No colour |

### Split

An object with `split` or `children` is a split. Any other object is a pane.

| Key | Value | Default |
|---|---|---|
| `split` | `"row"`: side by side. `"column"`: one above another. Required | |
| `children` | A list of 2 or more panes or splits. Required | |
| `size` | The share of this split inside its parent split, as for a pane | `1` |

### Pane

All keys are optional. `{}` is a pane with your default shell.

| Key | Value | Default |
|---|---|---|
| `size` | The share of the pane in its split, a whole number from 1 to 10000. A pane with `2` gets twice the share of one with `1`. Only for a child of a split | `1` |
| `name` | The name of the pane, up to 60 characters, not blank | No name |
| `color` | A colour, as for a tab | No colour |
| `jump` | The [jump slot](getting-started.md#pane-headers-and-dividers), from 1 to 9. Each slot once in a file | None |
| `focus` | `true`: this pane has the focus of its tab. At most one in a tab | The first pane in reading order |
| `shell` | A [profile name](settings.md#built-in-profiles), or `{ "program": "...", "args": ["..."] }` | The [`shell` of the settings](settings.md#shell) |
| `cwd` | The folder the pane starts in, up to 1024 characters | See [Folders](#folders) |
| `run` | A line that is typed into the shell first, followed by Enter. One line of up to 4096 characters, without control or invisible characters | Nothing |

In a `shell` object, `program` is required. It is a full path of up to 1024 characters. It cannot be a batch file, and cannot start with `\\` or `//`. `args` is optional: up to 64 strings of up to 4096 characters each.

A profile name must be one that your settings know, or a built-in one.

### Limits

A tab holds at most 64 panes. A file holds at most 256 tabs and 256 panes in all. Splits can be nested at most 48 deep.

## Folders

`cwd` takes the same forms as [`--cwd`](command-line.md#where-the-new-pane-starts), for the shell of the pane. One difference: it must be a full path, or `~` or a path from `/` for a WSL shell. Relative paths and variables such as `%USERPROFILE%` are not understood.

A pane without `cwd` starts where its shell starts on its own: in the folder its own arguments name, or else in the folder the running Terminal 3000 was started in. If a command started it, that is your user profile folder. It does not start in the folder you typed `t3k open` in.

If a folder does not exist, the layout still opens, and:

- The pane with that folder [says that it failed](troubleshooting.md#a-pane-from-a-command-says-it-failed). Its `run` line is not run.
- This is also so for a folder that is a file, or that cannot be entered in WSL.

For a WSL shell, a folder written as in Linux (from `/`) or as a `\\wsl.localhost\...` path is checked inside the distribution before the shell starts. The check asks WSL, so the pane can take a moment longer to start. If WSL has not answered within 30 seconds, the pane fails with a message. `~` is not checked, and neither is `/` written as a `\\wsl.localhost` path. A folder on a drive written as a Windows path is only looked at from Windows, so a drive that the distribution cannot reach is not noticed.

## Window size

`size` is in character cells. It measures the area below the tab bar, which the panes share with their headers and dividers. A window larger than the screen is made only as large as fits.

The cells are those of the [text size](mouse-and-scrolling.md#text-size) in use. `save-layout` while you are zoomed stores the numbers of columns and rows you have then, so the window can come out smaller or larger at another size.

With `"maximized": true` the window opens maximized. `size` is then the size it has when you restore it.

The new windows open on the monitor of the window you used last. If `open` started Terminal 3000, they open on the monitor of its first window. They come to the front, the last one of the file on top. The pane with the focus starts first. The others start after their window has been drawn.

## When something is wrong

A layout opens as a whole or not at all. If anything in it is refused, no window is opened. Each problem is listed with its place, such as `windows[0].tabs[1].root.children[2].cwd`. In such a place, counting starts at 0. A syntax error is given as a line and a column. At most 100 problems are listed, and the rest are counted.

For example, a misspelt key and a relative folder give this on the error output:

```
t3k: the layout is not valid: windows[0].tabs[0].root.children[0].shel: unknown key; expected one of: name, color, jump, focus, shell, cwd, run, size (and 1 more)
t3k: windows[0].tabs[0].root.children[1].cwd: not a full path; write one such as D:\work
```

A valid file can still be refused:

| Message starts with | Why |
|---|---|
| `nothing was opened: a shell of the layout is not there` | A profile's program was not found, for example `pwsh` is not installed |
| `nothing was opened: not every pane can be started` | A pane's shell cannot start in its folder, for example a WSL folder of another distribution |
| `nothing was opened: the panes do not fit` | The panes of a tab would be too small in the window. Make `size` larger or use fewer panes. With large text, fewer cells fit on the screen |
| `nothing was opened: too many panes` | All windows together would hold more than 256 panes |

A `program` in a `shell` object is not looked for beforehand. If it cannot be started, the layout opens and that pane says why.

A jump slot that an open pane already has stays with that pane. The new pane gets none, the layout still opens, and you get a warning:

```
t3k: warning: jump slot 1 stays with p2; p7 does not get it
```

## What is saved

Without `--window`, `save-layout` saves all windows. With it, only that one.

| Saved | How |
|---|---|
| Windows, tabs, panes and splits | With the sizes of the panes |
| Names, colours and jump slots | As they are |
| The focused pane of each tab and the shown tab of each window | |
| Window size and maximized state | For a maximized window, also the size it had before |
| Shell | See below |
| Folder | See below |
| `run` line | The one the pane was started with |

**Not saved:** zoom, the position of a window on the screen, the programs you started inside a pane, output and history.

### Shell

| The pane runs | What is written |
|---|---|
| A shell started from a profile that the settings still have | The profile name |
| A program given in place of a shell, with [`--`](command-line.md#a-program-instead-of-a-shell) or a `shell` object | `program` and `args` |
| Your default shell | Nothing. The pane gets the default shell of the time you open the layout |
| Another shell | `program` and `args` |

### Folder

The pane's current folder is saved, if its shell has reported it (see [Shell integration](settings.md#shell-integration)). Otherwise the folder the pane was started in is saved, if Terminal 3000 told it one. Otherwise no folder is saved.

For a current folder inside WSL:

- A pane that does not run `wsl.exe` gets a Windows path: `D:\...` for `/mnt/d/...`, else a `\\wsl.localhost\...` path.
- A `wsl.exe` pane gets `D:\...` for a folder under `/mnt/d`, unless the pane was started in a folder written as in Linux.
- Otherwise a `wsl.exe` pane gets the Linux form, such as `/home/user/project-a`, when the layout will reach the same distribution with it. When that is not certain, it gets the `\\wsl.localhost\...` form.

### Warnings

`save-layout` saves and warns in these cases:

| Warning | What happened |
|---|---|
| `pane p3: the folder ... is not saved: ...` | The pane's shell could not be opened in that folder. The pane is saved without a folder |
| `window w1: its panes do not fit on this screen, so the saved layout may not open` | The panes are too small even in a maximized window |

A window larger than the screen is saved as it would open. A window that is too small for its panes is saved larger, or as maximized.
