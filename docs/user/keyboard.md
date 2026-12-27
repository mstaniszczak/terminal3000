# Keyboard

This page lists the shortcuts of Terminal 3000 and explains how your typing reaches the programs inside it.

## Shortcuts

These are the shortcuts you have until you change them in the [settings file](settings.md#shortcuts).

### Windows

| Press | What happens |
|---|---|
| `Ctrl+Shift+N` | Open a new [window](getting-started.md#windows) |
| `Alt+F4` | [Close](getting-started.md#closing) the window |

### Tabs

| Press | What happens |
|---|---|
| `Ctrl+Shift+T` | Open a new tab |
| `Ctrl+Shift+Q` | Close the tab |
| `Ctrl+Tab` or `Ctrl+PageDown` | Go to the next tab |
| `Ctrl+Shift+Tab` or `Ctrl+PageUp` | Go to the previous tab |
| `Ctrl+Shift+1` to `Ctrl+Shift+9` | Go to the tab at that place in the bar |
| `Ctrl+Shift+F2` | [Rename](getting-started.md#names) the tab |

### Panes

| Press | What happens |
|---|---|
| `Ctrl+Shift+E` | Split the pane to the right |
| `Ctrl+Shift+O` | Split the pane downwards |
| `Ctrl+Shift+W` | Close the pane |
| `Alt` with an arrow key | Move the focus to the pane in that direction |
| `Alt+Shift` with an arrow key | Move a divider of the pane one cell in that direction |
| `Alt+1` to `Alt+9` | Go to the pane with that [jump slot](getting-started.md#pane-headers-and-dividers), in any window |
| `Ctrl+Shift+X` | Zoom the pane to fill the tab, or end the zoom |
| `Ctrl+Shift+B` | Make the panes equal in size |
| `Ctrl+Shift+S` | Swap the pane with the next one |
| `Ctrl+Shift+K` | Choose the [colour](getting-started.md#colours) of the pane |
| `Ctrl+Shift+R` | [Rename](getting-started.md#names) the pane |

Closing a pane or a tab ends the programs in it. Terminal 3000 [asks first](getting-started.md#closing) if one still runs. Closing the last one in a window closes that window.

### Clipboard

| Press | What happens |
|---|---|
| `Ctrl+Shift+C` or `Ctrl+Insert` | Copy the selected text |
| `Ctrl+Shift+V` or `Shift+Insert` | Paste |

### Scrolling

| Press | What happens |
|---|---|
| `Shift+PageUp` | Scroll back one page |
| `Shift+PageDown` | Scroll forward one page |
| `Ctrl+Shift+Home` | Scroll to the oldest line |
| `Ctrl+Shift+End` | Scroll to the newest line |

See [Mouse and scrolling](mouse-and-scrolling.md).

### Other

| Press | What happens |
|---|---|
| `Ctrl+Shift+F10` | Open the [menu](getting-started.md#the-menu) |
| `Alt+Space` | Open the window menu of Windows |

### When a shortcut has nothing to do

Some shortcuts cannot be used at times: there is only one tab or one pane, no pane has the jump slot, or the program uses the full screen, which has no history.

- `Ctrl+Tab`, `Ctrl+Shift+Tab`, `Ctrl+PageUp`, `Ctrl+PageDown`, `Alt` and `Alt+Shift` with arrow keys, `Alt` with a digit and the scrolling shortcuts then go to the program. A program receives `Ctrl+Tab` as a plain `Tab`.
- `Ctrl+Shift` with a letter or a digit does nothing, and the program receives nothing.

### Holding a shortcut down

Holding the key repeats the action for going to the next or previous tab, moving the focus, moving a divider and scrolling. Other shortcuts act once.

## Typing a name

While you type the [name](getting-started.md#names) of a tab or a pane, the keyboard works on the name only. Shortcuts do nothing and the program receives no keys. `Alt+F4` and `Alt+Space` still work.

| Press | What happens |
|---|---|
| `Enter` | Keep the name |
| `Esc` | Leave the name as it was |
| `Left`, `Right` | Move by one character |
| `Ctrl+Left`, `Ctrl+Right` | Move by one word |
| `Home`, `End` | Go to the start or the end |
| `Backspace`, `Delete` | Delete the character before or after the cursor |
| `Ctrl+V`, `Ctrl+Shift+V` or `Shift+Insert` | Paste the text of the clipboard |

A name is one line. Line breaks and tabs in pasted text are left out. **Edit > Paste** in the menu does not paste into the name: it keeps the name and pastes into the pane.

## Ctrl+C and Ctrl+V

Plain `Ctrl+C` and `Ctrl+V` belong to the program you are running. `Ctrl+C` usually interrupts a command, and the program decides what `Ctrl+V` does.

To copy, press `Ctrl+Shift+C`. To paste, press `Ctrl+Shift+V`.

While a large paste is still being sent, `Ctrl+C` also [stops the rest of it](clipboard-and-selection.md#stop-a-large-paste).

## Typing

- **AltGr** works for typing letters and symbols, for example `ą`, `ż` or `€` on layouts that have them.
- **Dead keys** work: press the accent key, then the letter.
- **Alt codes** on the numeric keypad work.
- **Alt with a key** is sent to the program, unless the combination is a shortcut above.
- **Function keys, arrows, `Home`, `End`, `Delete` and similar keys** are sent to the program, also together with `Shift`, `Ctrl` or `Alt` unless the combination is a shortcut above.

`Ctrl+Alt` is the same as AltGr for Windows, so none of the shortcuts above uses it.

When you type, the view jumps back to the newest line and the selection is cleared.

## A new line without sending

Some programs, such as Claude Code, let you start a new line in your message without sending it. Terminal 3000 sends these keys differently from a plain `Enter`:

| Press | Sent to the program |
|---|---|
| `Shift+Enter` or `Alt+Enter` | `Esc` followed by `Enter` |
| `Ctrl+Enter` | A line feed |

What happens then depends on the program.
