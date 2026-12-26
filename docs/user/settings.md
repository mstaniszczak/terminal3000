# Settings

This page tells you where the settings file is, what you can put in it and how to change shortcuts.

## The file

The file is `%APPDATA%\terminal3000\settings.json`. You do not need one: without it, the defaults are used.

To open it, choose **File > Open settings**. If there is no file, it is first created with all the defaults. It opens in the program Windows uses to edit or open `.json` files, or in Notepad if neither works.

Terminal 3000 reads the file when it starts, and again when you choose **File > Reload settings**. It does not notice on its own that you have saved the file. Neither command has a shortcut unless you [give it one](#shortcuts).

## What you can set

```json
{
  "version": 1,
  "shell": { "program": "C:\\Windows\\System32\\cmd.exe", "args": [] },
  "scrollback": 10000,
  "tab_bar": "auto",
  "shortcuts": {
    "tab.new": ["Ctrl+Shift+T", "Ctrl+Shift+J"],
    "pane.zoom": []
  }
}
```

The file is plain JSON, saved as UTF-8: no comments and no trailing commas. You can leave out any key, and it then has its default. In a path, write every `\` twice.

### `shell`

What the first pane, every new tab and every new window run. `null`, the default, means Windows PowerShell. Otherwise give `program` and, if you need them, `args`, a list of strings.

`program` must be a full path, and not a batch file (`.bat` or `.cmd`). If it cannot be started, the pane says why.

A change takes effect for tabs and windows you open after reloading. A split still runs the same shell as the pane you split.

### Other settings

| Key | Values | Default | What it does |
|---|---|---|---|
| `version` | `1` | `1` | The version of the file format |
| `scrollback` | A whole number from 0 to 100000 | `5000` | Lines of history each pane keeps. Applies to panes opened after reloading |
| `tab_bar` | `"always"`, `"auto"` | `"always"` | `"auto"` shows the tab bar only when there is more than one tab, and while you [type the name](getting-started.md#names) of a tab |
| `pane_header` | `"auto"`, `"always"`, `"never"` | `"auto"` | When panes have headers. `"auto"` means in a tab with more than one pane, for a single pane that has a [name](getting-started.md#names), and while you type one. With `"never"` panes cannot be renamed |
| `menu_bar` | `true`, `false` | `true` | Whether the menu bar is shown |
| `confirm_close` | `"alive"`, `"never"` | `"alive"` | `"alive"` [asks before closing](getting-started.md#closing) something in which a program still runs. `"never"` closes at once |

`tab_bar`, `pane_header`, `menu_bar`, `confirm_close` and `shortcuts` take effect as soon as you reload, in every window.

If you hide the menu bar, the [menu button](getting-started.md#the-menu) on the tab bar and `Ctrl+Shift+F10` still open the menus. If the tab bar is hidden too, only the shortcut does. If you also remove that shortcut, give `settings.open` or `settings.reload` a shortcut of its own, or edit the file yourself and restart.

## Shortcuts

`shortcuts` maps the name of a command to a list of shortcuts, or to one shortcut as a string.

- The list replaces the defaults of that command. To keep a default, repeat it.
- An empty list removes all shortcuts of the command.
- A command you do not name keeps its defaults.
- A command can have up to 8 shortcuts. The menu shows the first.

If you give a command a shortcut that is another command's default, your choice wins. If two of your own entries ask for the same shortcut, only one command gets it and the other is reported as a problem. If none of the shortcuts in a list can be used, the command keeps those of its defaults that are still free.

### How to write a shortcut

Any of `Ctrl`, `Alt` and `Shift`, then one key, joined with `+`, for example `Ctrl+Shift+J`. Upper and lower case do not matter.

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
| `tab.new`, `tab.close`, `tab.next`, `tab.previous` | New tab, close, next, previous |
| `tab.go:1` to `tab.go:9` | Go to the tab at that place |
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
| `copy`, `paste` | Clipboard |
| `scroll.page-up`, `scroll.page-down`, `scroll.top`, `scroll.bottom` | Scrolling |
| `menu.open`, `settings.open`, `settings.reload` | The menu and the settings file |

The names are case sensitive.

## If the file has a mistake

A mistake never stops Terminal 3000.

| Mistake | What happens |
|---|---|
| The file cannot be read as a whole: a syntax error, not UTF-8, larger than 1 MiB, or a newer `version` | At start the defaults are used. On reload the settings you had stay |
| One value or shortcut is wrong, or a key is unknown | That one is ignored or has its default. The rest is taken |

One line on the bottom row of the focused pane, in the window you are using, says how many problems there are and describes the first. It goes away when you next press a key. For example:

```
settings.json: 1 problem: line 3, column 5: ...; using the defaults
```

After a reload the line ends with `; the previous settings stay` instead, if the whole file was refused. Every problem and warning is written to `error.log`. See [Log files](troubleshooting.md#log-files).
