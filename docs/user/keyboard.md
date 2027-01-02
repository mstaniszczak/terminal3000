# Keyboard

This page lists the shortcuts of Terminal 3000 and explains how your typing reaches the programs inside it.

## Shortcuts

These are the shortcuts you have until you change them in the [settings file](settings.md#shortcuts).

### Windows

| Press | What happens |
|---|---|
| `Ctrl+Shift+N` | Open a new [window](getting-started.md#windows) |
| `Alt+F4` | [Close](getting-started.md#closing) the window |

**File > Exit**, which closes all windows at once, has no shortcut. You can [give it one](settings.md#command-names) as `app.exit`.

### Tabs

| Press | What happens |
|---|---|
| `Ctrl+Shift+T` | Open a new tab |
| `Ctrl+Shift+Q` | Close the tab |
| `Ctrl+Tab` or `Ctrl+PageDown` | Go to the next tab |
| `Ctrl+Shift+Tab` or `Ctrl+PageUp` | Go to the previous tab |
| `Ctrl+Shift+1` to `Ctrl+Shift+9` | Go to the tab at that place in the bar |
| `Ctrl+Shift+F2` | [Rename](getting-started.md#names) the tab |
| `Ctrl+Shift+A` | [Type in all panes](getting-started.md#type-in-all-panes) of the tab, or stop doing that |

### Panes

| Press | What happens |
|---|---|
| `Ctrl+Shift+E` | Split the pane to the right |
| `Ctrl+Shift+O` | Split the pane downwards |
| `Ctrl+Shift+W` | Close the pane |
| `Alt` with an arrow key | Move the focus to the pane in that direction |
| `Alt+Shift` with an arrow key | Move a divider of the pane one cell in that direction |
| `Alt+1` to `Alt+9` | Go to the pane with that [jump slot](getting-started.md#pane-headers-and-dividers), in any window |
| `Ctrl+Shift+J` | Go to the [next pane that waits](claude-code-alerts.md#next-waiting-pane) for you, in any tab and window |
| `Ctrl+Shift+X` | Zoom the pane to fill the tab, or end the zoom |
| `Ctrl+Shift+B` | Make the panes equal in size |
| `Ctrl+Shift+S` | Swap the pane with the next one |
| `Ctrl+Shift+K` | Choose the [colour](getting-started.md#colours) of the pane |
| `Ctrl+Shift+R` | [Rename](getting-started.md#names) the pane |

Closing a pane or a tab ends the programs in it. Terminal 3000 [asks first](getting-started.md#closing) if one still runs or files are being copied for a pane you close. Closing the last one in a window closes that window.

### Clipboard

| Press | What happens |
|---|---|
| `Ctrl+Shift+C` or `Ctrl+Insert` | Copy the selected text |
| `Ctrl+Shift+V` or `Shift+Insert` | Paste |

### Search

| Press | What happens |
|---|---|
| `Ctrl+Shift+F` | [Find text](searching.md) in the pane |

The [keys of the search bar](searching.md#keys) are listed with it.

### Scrolling

| Press | What happens |
|---|---|
| `Shift+PageUp` | Scroll back one page |
| `Shift+PageDown` | Scroll forward one page |
| `Ctrl+Shift+Home` | Scroll to the oldest line |
| `Ctrl+Shift+End` | Scroll to the newest line |

See [Mouse and scrolling](mouse-and-scrolling.md).

### Text size

| Press | What happens |
|---|---|
| `Ctrl+=` or `Ctrl` with `+` on the numeric keypad | Make the text larger |
| `Ctrl` with `-` on the numeric keypad | Make the text smaller |
| `Ctrl+0` or `Ctrl` with `0` on the numeric keypad | Go back to the size in the settings |

See [Text size](mouse-and-scrolling.md#text-size).

The `-` key of the main keyboard does not zoom: `Ctrl+-` and `Ctrl+Shift+-` go to the program, where shells use them for undo. Without a numeric keypad, turn the wheel with `Ctrl` held, use the **View** menu, or [give `zoom.out` a shortcut](settings.md#shortcuts). `Ctrl+Shift+=` does not zoom either.

Because these are shortcuts, programs do not receive them. This matters for `Ctrl` with keypad `-`, which otherwise sends the same as `Ctrl+-`, and, with the [kitty keyboard protocol](#kitty-keyboard-protocol), for all of them. To give a key back to the program, [remove or change the shortcut](settings.md#shortcuts). With Num Lock off, keypad `0` is `Insert`, so `Ctrl` with it [copies](#clipboard) instead.

### Other

| Press | What happens |
|---|---|
| `Ctrl+Shift+F10` | Open the [menu](getting-started.md#the-menu) |
| `Alt+Space` | Open the window menu of Windows |

### When a shortcut has nothing to do

Some shortcuts cannot be used at times: there is only one tab or one pane, no pane has the jump slot, or the program uses the full screen, which has no history.

- `Ctrl+Tab`, `Ctrl+Shift+Tab`, `Ctrl+PageUp`, `Ctrl+PageDown`, `Alt` and `Alt+Shift` with arrow keys, `Alt` with a digit and the scrolling shortcuts then go to the program. A program receives `Ctrl+Tab` as a plain `Tab`, unless it has turned on the [kitty keyboard protocol](#kitty-keyboard-protocol).
- `Ctrl+Shift` with a letter or a digit does nothing, and the program receives nothing.

### Holding a shortcut down

Holding the key repeats the action for going to the next or previous tab, moving the focus, moving a divider, scrolling and making the text larger or smaller. Other shortcuts act once.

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

While files are being [sent through the pane](dropping-files.md#while-files-are-being-sent), `Ctrl+C` and `Ctrl+Break` cancel the send. No other key or typed text reaches the program then. Shortcuts work. In the moment between your yes to the send and its start, [any key cancels](dropping-files.md#after-the-drop), and the pane then takes no keys for one second.

## Typing

- **AltGr** works for typing letters and symbols, for example `ą`, `ż` or `€` on layouts that have them.
- **Dead keys** work: press the accent key, then the letter.
- **Alt codes** on the numeric keypad work.
- **Alt with a key** is sent to the program, unless the combination is a shortcut above. `Alt+V`, for example, is sent as `Esc` followed by `v`, or as `Esc [118;3u` to a program that has turned on the [kitty keyboard protocol](#kitty-keyboard-protocol).
- **Function keys, arrows, `Home`, `End`, `Delete` and similar keys** are sent to the program, also together with `Shift`, `Ctrl` or `Alt` unless the combination is a shortcut above.

`Ctrl+Alt` is the same as AltGr for Windows, so none of the shortcuts above uses it.

When you type, the view jumps back to the newest line and the selection is cleared.

## A new line without sending

Some programs, such as Claude Code, let you start a new line in your message without sending it. Terminal 3000 sends these keys differently from a plain `Enter`:

| Press | Sent to the program | With the [kitty keyboard protocol](#kitty-keyboard-protocol) turned on by the program |
|---|---|---|
| `Shift+Enter` | `Esc` followed by `Enter` | `Esc [13;2u` |
| `Alt+Enter` | `Esc` followed by `Enter` | `Esc [13;3u` |
| `Ctrl+Enter` | A line feed | `Esc [13;5u` |

What happens then depends on the program.

## Kitty keyboard protocol

Some keys normally reach a program looking the same: `Shift+Enter` like `Alt+Enter`, `Ctrl+Enter` like `Ctrl+J`, `Ctrl+I` like `Tab`, and `Ctrl+M` like `Enter`. And `Esc` sends the character that other keys start their sequences with. A program can ask for the kitty keyboard protocol to tell them apart. Terminal 3000 allows it only if you set [`kitty_keyboard`](settings.md#kitty-keyboard-protocol) to `true`.

Turn it on if you use a program that needs to tell such keys apart, for example one that does one thing on `Shift+Enter` and another on `Enter`. With the setting off, a program's request for the protocol has no effect. Then, and while no program has asked, every key is sent as described above.

With the setting on, and in its basic mode, a program that has asked gets for example:

| Press | Sent to the program |
|---|---|
| `Shift+Enter` | `Esc [13;2u` |
| `Ctrl+Enter` | `Esc [13;5u` |
| `Alt+Enter` | `Esc [13;3u` |
| `Esc` | `Esc [27u` |
| `Ctrl+I` | `Esc [105;5u`, while `Tab` stays a tab |
| `Ctrl+M` | `Esc [109;5u`, while `Enter` stays `Enter` |

With Caps Lock or Num Lock on, the sequences also say so. Letters and other typed text are sent as before, unless the program asks for every key as a sequence. A character typed with AltGr reaches the program as that character, without a `Ctrl` or `Alt` of its own.

A program can also ask to hear when keys are released. If the window loses the focus while you hold keys, such a program hears of their release right then.

The shortcuts of Terminal 3000 still come first: a program does not receive them. A program can nest the modes of the protocol eight deep on each screen.

### Why it is off by default

A Windows program that turns the protocol on but reads keys as console records gets nothing for the keys the protocol changes: `Esc`, `Ctrl+C`, `Shift+Enter` and others seem dead in it. Programs in WSL receive them, as do Windows programs that read their input as escape sequences.

A program that uses the protocol is expected to turn it off when it ends. If it dies first, the protocol can stay on, and the shell after it misses those keys, or receives sequences it may not understand. Terminal 3000 does not turn it off on its own, not at the next prompt either. [Troubleshooting](troubleshooting.md#esc-ctrlc-or-shiftenter-do-nothing-in-a-program) says what to do.
