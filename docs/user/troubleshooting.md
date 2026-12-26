# Troubleshooting

This page explains the messages you may see, where the log files are, and the limitations you may run into.

## When the shell ends

A line appears below the last output:

| Message | Meaning |
|---|---|
| `[process exited with code N]` | The shell ended and returned the code `N`. `0` usually means a normal exit |
| `[process ended]` | The shell ended without a known code |
| `[the pane failed: ...]` | The shell could not be started or the terminal stopped working. The text after the colon says why |

The pane stays so that you can read and copy the output. You cannot restart the shell in it. Close the pane with `Ctrl+Shift+W`, or open a new tab with `Ctrl+Shift+T`.

## Messages on the bottom row

An error that the terminal can recover from, or the reason a command was refused, is shown on the bottom row of a pane, over the output, on a red background. It goes away when you next press a key.

| Message starts with | What to do |
|---|---|
| `paste failed: the clipboard holds ...` | The clipboard text is over the 16 MiB limit. Paste less, or use a file |
| `paste failed: the previous paste is still being sent` | Wait for the earlier paste to finish, then paste again |
| `copy failed:` or `paste failed: another program holds the clipboard` | Try again |
| `the paste was cut off` | The program ended before it received all of the text |
| `opening a window failed: ...` | No [window](getting-started.md#windows) was opened and nothing changed. The text after the colon says why |
| `the pane is too small ...` or `there is no room ...` | Enlarge the window, or close or resize other panes |
| `pane headers are off (pane_header: never) ...` | A pane is [renamed](getting-started.md#names) in its header. Set [`pane_header`](settings.md#other-settings) to `auto` or `always` and reload the settings |
| `control commands do not work: ...` or `control commands stopped working: ...` | The [commands](command-line.md) cannot reach this Terminal 3000. The text after the colon says why. The rest works as usual. Restart the terminal |
| `the line to run was not typed: ...` | A pane was opened [with `--run`](command-line.md#a-line-to-run), but the line did not reach it. Type it yourself |
| `settings.json: ...` | Something in the settings file was not taken. See [If the file has a mistake](settings.md#if-the-file-has-a-mistake) |

### Questions

A question is shown on the bottom row too, on a blue background. It waits for your answer.

| Question starts with | What it asks | More |
|---|---|---|
| `Close this pane?` | Whether to close a pane whose program still runs | [Closing](getting-started.md#the-question-before-closing) |
| `Close tab ...` or `Close the last tab ...` | Whether to close a tab and end the programs in it | [Closing](getting-started.md#the-question-before-closing) |
| `Close the window ...` or `Close window?` | Whether to close the window and end the programs in it | [Closing](getting-started.md#the-question-before-closing) |
| `Paste ...` | Whether to paste text that has a line break | [Clipboard](clipboard-and-selection.md#the-question-before-pasting-several-lines) |

The full wordings of the questions about closing are:

```
Close this pane? Its program is still running. Enter = close, Esc = keep
Close tab 2 "name" and end 3 programs? Enter = close, Esc = keep
Close the last tab "name" and end 3 programs? Enter = close, Esc = keep
Close the window and end 3 programs? Enter = close, Esc = keep
```

With one program, they say `1 program`. A long tab name is cut off with `…`. In a narrow pane a shorter wording is used: first the name of the tab is left out, then more of the text, for example `Close tab 2? Enter = close, Esc = keep` or `Close? Enter = close, Esc = keep`. The shortest are `Close? Enter/Esc` and `Enter/Esc?`.

## Commands

These are about the [commands](command-line.md) `split`, `new-tab`, `new-window`, `focus`, `open` and `save-layout`.

### "Terminal 3000 is not running"

The command ends with exit code 3. The application must be open: the commands do not start it yet. Start Terminal 3000 and run the command again.

You can also see this when you type the command outside Terminal 3000, after you closed the instance that was started first while [another one](command-line.md#two-running-instances) still runs. Type the command in a pane of that one.

### "busy"

While a menu is open, or you drag or resize a window by its title bar or border, commands wait. After about 10 seconds the answer is `busy`, and the command is not carried out. Close the menu or let go of the window, then run it again.

### A pane from a command says it failed

If the folder given to `--cwd`, or the `cwd` of a pane in a [layout](layouts.md#folders), does not exist, the command answers `"ok":true`, but the new pane shows:

```
[the pane failed: cannot start ...: the folder ... does not exist]
```

Close the pane with `Ctrl+Shift+W` and run the command again with a folder that exists.

A folder written as in Linux, such as `--cwd /home/user/project-a`, is different. The pane does not fail: `wsl.exe` prints its own error line, and the shell is in `/`.

### "the layout is not valid: ..."

`t3k open` opened nothing, because the file has a mistake. Each line on the error output names a place in the file and what is wrong there. Fix them and run the command again. See [When something is wrong](layouts.md#when-something-is-wrong) and [The file format](layouts.md#the-file-format).

### "nothing was opened: ..."

The file was read, but it cannot be opened as it is, for example a shell is not installed or the panes do not fit. See the [list of reasons](layouts.md#when-something-is-wrong).

### "... is there already; --force writes over it"

`t3k save-layout` does not replace a file by itself. Choose another name, or add `--force`.

### "... there is no such layout file"

The message shows the path that `t3k open` looked for. A name such as `project-a` means a file in `%APPDATA%\terminal3000\layouts`. A value ending in `.json`, or with `\`, `/` or `:`, is a path. See [Where layouts live](layouts.md#where-layouts-live).

## The title says "drawing failed, trying again"

Terminal 3000 could not draw and is retrying. The titles of all its windows say so, and return to normal when drawing works again. If it does not, restart the terminal and look at the error log.

## The terminal does not start

If you started it from File Explorer or a shortcut, a message box shows the reason. If you started it from a shell, the reason is printed there, on the error output, and no box appears. The reason is also written to `error.log` (see [Log files](#log-files)). For example, `neither Cascadia Mono nor Consolas is installed` means you need to install one of those fonts.

## Log files

The logs are in `%LOCALAPPDATA%\terminal3000\logs`. Paste that path into the address bar of File Explorer.

| File | Contents |
|---|---|
| `error.log` | Errors the program reported |
| `panic.log` | Short notes about internal crashes |

A file exists only after something has been written to it. Look through a log before you share it: error messages can contain file paths.

## Known limitations

| Limitation | What this means for you |
|---|---|
| Nothing is saved on its own | Windows, tabs, names and colours are gone when you end Terminal 3000, unless you [save a layout](layouts.md) |
| No settings for looks | You cannot change the font, font size or colors |
| No zoom | `Ctrl` with the wheel or with `+` and `-` does not change the text size |
| No search | You cannot search the scrollback |
| Links are not clickable | Select and copy the address |
| No drag and drop | Dropping a file on the window does nothing. Type or paste its path |
| No bell | A program's bell makes no sound and no visual signal |
| One underline style | Double, curly, dotted and dashed underlines look like a plain underline |
| Extra mouse buttons and sideways scrolling | They are ignored |
| Windows PowerShell 5.1: typed text in the wrong place after a pane gets wider | If the prompt was long enough to wrap in a narrow pane and the pane then gets wider (you drag a divider, a neighbouring pane closes, or the pane moves to a new tab), what you type next is drawn at the wrong place on the prompt line. The command itself is not affected and runs correctly. Press `Enter`, or `Ctrl+L` before typing, to put the line right. The cause is PSReadLine 2.0.0, the line editor that Windows PowerShell 5.1 loads, not the terminal. `cmd` is not affected |
