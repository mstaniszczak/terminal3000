# Restoring the session

This page tells you how to have your windows, tabs and panes back at the next start, what comes back and what does not.

## Turn it on

Restoring is off by default. Add this to the [settings file](settings.md), save it and choose **File > Reload settings**:

```json
{
  "restore_session": true
}
```

From then on what you have open is saved, and the next plain [start](#when-a-start-restores) opens it again. The shells in it are new ones: no running program survives the end of Terminal 3000.

With `false`, nothing is saved or restored. The saved file stays where it is.

## When a start restores

The session is restored when you start `t3k` without arguments, for example from the Start menu, and Terminal 3000 is not running yet.

| Start | What opens |
|---|---|
| `t3k`, not running | The saved session |
| `t3k --no-restore`, not running | One window with one pane, as without the setting. The run has [no session](#runs-without-a-session) |
| `t3k`, already running | A new window, [as usual](getting-started.md#starting-it-again). Nothing is restored |
| A [command that starts Terminal 3000](command-line.md#when-terminal-3000-is-not-running): `new-window`, `new-tab` or `open` | What the command asks for. The run has no session |

`--no-restore` cannot be combined with other arguments.

### Runs without a session

A Terminal 3000 that was started with `--no-restore`, or by a command, has no session for as long as it runs. It never writes, renames or deletes `session.json`, so the saved session stays as it is. Turning `restore_session` on with **File > Reload settings** changes nothing in such a run.

So if a script's `t3k new-tab` was what started Terminal 3000, a later plain `t3k` only opens a new window in that running program. The saved session comes back at a plain start after that program has ended.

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

- when you close the last window, or choose **File > Exit**,
- at once when you sign out of Windows, shut it down or restart it,
- while Terminal 3000 runs, 30 seconds after something has happened, if what is open has changed. After a crash, or if the program is ended by force, the next start opens what was saved last.

**File > Exit** closes all windows at once and saves all of them, so this is how several windows come back. Closing your windows one by one does not do that. This is what closing does to the session:

| You do this | The next plain start opens |
|---|---|
| Choose **File > Exit** | All windows, with their tabs and panes |
| Close a window while others stay open | Not that window. If you close your windows one by one, only the last one comes back |
| Close the last window | That window, with its tabs |
| Close the only tab of the last window, when it has several panes | That tab |
| Close the only pane of the last window, with **Close pane** or **Close tab**, or by `exit` with [`close_on_exit`](settings.md#other-settings) set to `"success"` | One new window, as usual. `session.json` is deleted |

## The file

The session is in `%APPDATA%\terminal3000\session.json`, beside the settings file. It has the format of a [layout](layouts.md#the-file-format), without lines to run. A write that fails leaves the previous file as it was.

A program that is written out in the file, with `program` and `args`, is started only if your settings have exactly that as a shell: the default shell, the `shell` setting, a profile or a built-in shell. Otherwise the pane gets the default shell and says so.

### A copy before a shell is replaced

A restore can give a pane the default shell in place of what the file says: the [profile was removed](#messages), or the program is [not one of your shells](#the-file). The next save then records the default shell for that pane. So before that, the file is copied beside itself as `session.before.json`, then `session.before-2.json` and so on up to `session.before-20.json`.

- One copy is made for each restore that replaces something, however many panes it touches.
- Each copy takes the first of these names that is free, and the message names it.
- Terminal 3000 does not overwrite or delete these copies. Delete the ones you do not need.
- The restore happens also when no copy can be made. The message then starts `no copy of the session could be kept (<why>):`, and `<why>` is `20 earlier copies are there already` when all the names are taken.

To get the old arrangement back, for example after you have mistyped the name of a profile:

1. End Terminal 3000 with **File > Exit**. Do this first: ending it saves the session again.
2. Correct the [settings file](settings.md).
3. In `%APPDATA%\terminal3000`, copy the kept file you want over `session.json`. The message over the pane named it.
4. Start `t3k` without arguments, with `restore_session` on.

## When a copy keeps no session

A copy of Terminal 3000 that runs as administrator neither restores nor saves the session. The same holds for a copy that runs [beside another one](command-line.md#more-than-one-running-program). After a plain start with the setting on, the bottom row says so.

## Messages

| Message | What happened |
|---|---|
| `the session was not restored; the file is kept as session.rejected.json: <why>` | The file cannot be opened, for example it is damaged, or it names the `pwsh` profile and PowerShell 7 is no longer found. You get the usual window. The file is renamed, to `session.rejected-2.json` and so on if the name is taken |
| `the old session.json cannot be read; the file is kept as session.rejected.json: <why>` | The same, found before the file was about to be replaced, when you turned the setting on while Terminal 3000 was running |
| `...; the session will not be saved, as session.json cannot be renamed (<error>): <why>` | The file cannot be put aside. It is left alone, and nothing is saved until you start Terminal 3000 again. This also happens when 20 rejected files are there already |
| `a copy is kept as session.before.json: the session names the profile "NAME", which your settings do not have; the default shell was started instead` | You removed or renamed that profile. Only that pane gets the default shell, and the rest is restored. The next save records the default shell for it. A long name is cut off. A [layout](layouts.md) with an unknown profile is still refused by `t3k open` |
| `the session was restored without window 1 tab 2 pane 1, which could not be opened: <why>` | The rest of the session is open |
| `the folder C:\... does not exist; started in the default folder` | The pane's folder is gone. A folder that cannot be reached gets a message like it |
| `a copy is kept as session.before.json: the session names a program that your settings do not have as a shell; the default shell was started instead` | See [The file](#the-file) |
| `the session is neither restored nor saved: this copy of the program runs as administrator` | See [When a copy keeps no session](#when-a-copy-keeps-no-session). Or `... runs beside another one` |
| `the session was not saved: <error>` | Writing failed. It is shown over a pane, or in an error box when the program ends |
| `<path>: the session could not be removed: <error>` | Shown in an error box when the program ends |
