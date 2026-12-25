# Keyboard

This page lists the shortcuts of Terminal 3000 and explains how your typing reaches the programs inside it.

## Shortcuts

| Press | What happens |
|---|---|
| `Ctrl+Shift+C` or `Ctrl+Insert` | Copy the selected text |
| `Ctrl+Shift+V` or `Shift+Insert` | Paste |
| `Shift+PageUp` | Scroll back one page |
| `Shift+PageDown` | Scroll forward one page |
| `Ctrl+Shift+Home` | Scroll to the oldest line |
| `Ctrl+Shift+End` | Scroll to the newest line |
| `Alt+Space` | Open the window menu of Windows |
| `Alt+F4` | Close the window, without asking |

The four scroll shortcuts go to the program instead when it uses the full screen, as editors and pagers usually do. See [Mouse and scrolling](mouse-and-scrolling.md).

You cannot change the shortcuts yet.

## Ctrl+C and Ctrl+V

Plain `Ctrl+C` and `Ctrl+V` belong to the program you are running. `Ctrl+C` usually interrupts a command, and the program decides what `Ctrl+V` does.

To copy, press `Ctrl+Shift+C`. To paste, press `Ctrl+Shift+V`.

## Typing

- **AltGr** works for typing letters and symbols, for example `ą`, `ż` or `€` on layouts that have them.
- **Dead keys** work: press the accent key, then the letter.
- **Alt codes** on the numeric keypad work.
- **Alt with a key** is sent to the program.
- **Function keys, arrows, `Home`, `End`, `Delete` and similar keys** are sent to the program, also together with `Shift`, `Ctrl` or `Alt` unless the combination is in the table above.

`Ctrl+Alt` is the same as AltGr for Windows, so no shortcut of Terminal 3000 uses it.

When you type, the view jumps back to the newest line and the selection is cleared.

## A new line without sending

Some programs, such as Claude Code, let you start a new line in your message without sending it. Terminal 3000 sends these keys differently from a plain `Enter`:

| Press | Sent to the program |
|---|---|
| `Shift+Enter` or `Alt+Enter` | `Esc` followed by `Enter` |
| `Ctrl+Enter` | A line feed |

What happens then depends on the program.
