# Restoring the session

This page tells you how to have your windows, tabs and panes back at the next start, what comes back and what does not.

## Turn it on

Restoring is off by default. Add this to the [settings file](settings.md), save it and choose **File > Reload settings**:

```json
{
  "restore_session": true
}
```

From then on what you have open is saved, and the next [start](getting-started.md#start-it) opens it again. The shells in it are new ones: no running program survives the end of Terminal 3000.

With `false`, nothing is saved or restored. The saved file stays where it is.

## When a start restores

The session is restored when you start `t3k` without arguments, for example from the Start menu, and Terminal 3000 is not running yet.

| Start | What opens |
|---|---|
| `t3k`, not running | The saved session |
| `t3k --no-restore`, not running | One window with one pane, as without the setting |
| `t3k`, already running | A new window, [as usual](getting-started.md#starting-it-again). Nothing is restored |
| A [command that starts Terminal 3000](command-line.md#when-terminal-3000-is-not-running): `new-window`, `new-tab` or `open` | What the command asks for |

`--no-restore` cannot be combined with other arguments.

**A start that does not restore still replaces the saved session.** What you have open in it is saved in the usual way, also after `--no-restore` or a command. To keep an older session, copy `session.json` first, or save a [layout](layouts.md).

## What comes back

- Windows, with their size in columns and rows, and whether they were maximized.
- Tabs, with their order, names, colours and the tab that was shown.
- Splits and the sizes of the panes.
- Pane names, colours, jump slots and the focused pane of each tab.
- The shell or profile of each pane. It stays the same also if you have changed the default shell since.
- The folder of each pane, as far as it is known, as [`save-layout` stores it](layouts.md#folder).

These do not come back:

- The position of a window on the screen, and its monitor.
- A zoomed pane, and [typing in all panes](getting-started.md#type-in-all-panes).
- A [zoom of the text](mouse-and-scrolling.md#text-size). A window that was saved while you were zoomed has the same numbers of columns and rows, so it can come out smaller or larger.
- Output and history, running programs, and [lines to run](command-line.md#a-line-to-run).

A pane that ran a program instead of a shell, started with [`--`](command-line.md#a-program-instead-of-a-shell) or with a `shell` object of a layout, comes back with your default shell, in its folder.

A window that does not fit on the screen is made smaller, and its panes with it.

## When it is saved

The session is saved:

- when you close the last window,
- at once when you sign out of Windows, shut it down or restart it,
- while Terminal 3000 runs, 30 seconds after something has happened, if what is open has changed. After a crash, or if the program is ended by force, the next start opens what was saved last.

There is no command to quit: closing the windows ends Terminal 3000. This is what closing does to the session:

| You do this | The next start opens |
|---|---|
| Close a window while others stay open | Not that window. If you close your windows one by one, only the last one comes back |
| Close the last window | That window, with its tabs |
| Close the only tab of the last window, when it has several panes | That tab |
| Close the only pane of the last window, with **Close pane** or **Close tab**, or by `exit` with [`close_on_exit`](settings.md#other-settings) set to `"success"` | One new window, as usual. `session.json` is deleted |

## The file

The session is in `%APPDATA%\terminal3000\session.json`, beside the settings file. It has the format of a [layout](layouts.md#the-file-format), without lines to run. A write that fails leaves the previous file as it was.

A program that is written out in the file, with `program` and `args`, is started only if your settings have exactly that as a shell: the default shell, the `shell` setting, a profile or a built-in shell. Otherwise the pane gets the default shell and says so.

## When a copy keeps no session

A copy of Terminal 3000 that runs as administrator neither restores nor saves the session. The same holds for a copy that runs [beside another one](command-line.md#more-than-one-running-program). With the setting on, the bottom row says so.

## Messages

| Message | What happened |
|---|---|
| `the session was not restored; the file is kept as session.rejected.json: <why>` | The file cannot be opened, for example it is damaged, or it names a profile that you have removed. You get the usual window. The file is renamed, to `session.rejected-2.json` and so on if the name is taken |
| `the old session.json cannot be read; the file is kept as session.rejected.json: <why>` | The same, found before the file was about to be replaced, for example after `--no-restore` |
| `...; the session will not be saved, as session.json cannot be renamed (<error>): <why>` | The file cannot be put aside. It is left alone, and nothing is saved until you start Terminal 3000 again. This also happens when 20 rejected files are there already |
| `the session was restored without window 1 tab 2 pane 1, which could not be opened: <why>` | The rest of the session is open |
| `the folder C:\... does not exist; started in the default folder` | The pane's folder is gone. A folder that cannot be reached gets a message like it |
| `the session names a program that your settings do not have as a shell; the default shell was started instead` | See [The file](#the-file) |
| `the session is neither restored nor saved: this copy of the program runs as administrator` | See [When a copy keeps no session](#when-a-copy-keeps-no-session). Or `... runs beside another one` |
| `the session was not saved: <error>` | Writing failed. It is shown over a pane, or in an error box when the program ends |
| `<path>: the session could not be removed: <error>` | Shown in an error box when the program ends |
