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

An error that the terminal can recover from, or the reason a command was refused, is shown on the bottom row of a pane, over the output. It goes away when you next press a key.

| Message starts with | What to do |
|---|---|
| `paste failed: the clipboard holds ...` | The clipboard text is over the 16 MiB limit. Paste less, or use a file |
| `paste failed: the previous paste is still being sent` | Wait for the earlier paste to finish, then paste again |
| `copy failed:` or `paste failed: another program holds the clipboard` | Try again |
| `the paste was cut off` | The program ended before it received all of the text |
| `'...' is not available yet` | The shortcut belongs to a feature that is [not there yet](keyboard.md#shortcuts-that-do-nothing-yet) |
| `the pane is too small ...` or `there is no room ...` | Enlarge the window, or close or resize other panes |
| `pane headers are off (pane_header: never) ...` | A pane is [renamed](getting-started.md#names) in its header. Set [`pane_header`](settings.md#other-settings) to `auto` or `always` and reload the settings |
| `settings.json: ...` | Something in the settings file was not taken. See [If the file has a mistake](settings.md#if-the-file-has-a-mistake) |

## The title says "drawing failed, trying again"

Terminal 3000 could not draw its window and is retrying. The title returns to normal when drawing works again. If it does not, restart the terminal and look at the error log.

## The terminal does not start

A message box shows the reason. For example, `neither Cascadia Mono nor Consolas is installed` means you need to install one of those fonts.

## An extra console window appears

This is expected for now. Do not close it while you use the terminal, because that ends the terminal too.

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
| One window only | Start `t3k.exe` again for another window |
| Names and colours are not saved | The names and colours of tabs and panes are gone when you end Terminal 3000 |
| No settings for looks | You cannot change the font, font size or colors |
| No zoom | `Ctrl` with the wheel or with `+` and `-` does not change the text size |
| No search | You cannot search the scrollback |
| Links are not clickable | Select and copy the address |
| No drag and drop | Dropping a file on the window does nothing. Type or paste its path |
| No bell | A program's bell makes no sound and no visual signal |
| One underline style | Double, curly, dotted and dashed underlines look like a plain underline |
| Extra mouse buttons and sideways scrolling | They are ignored |
| No close confirmation | Closing a pane, a tab or the window ends the programs in it |
