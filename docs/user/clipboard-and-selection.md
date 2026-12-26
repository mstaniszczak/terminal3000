# Clipboard and selection

This page shows you how to select, copy and paste text.

## Select text

| To select | Do this |
|---|---|
| Any stretch of text | Drag with the left button |
| A word | Double-click |
| A line | Triple-click |
| A rectangular block | Hold `Alt` and drag |
| More or less than you have now | `Shift`+click where the selection should end |

To select more than fits in the window, drag past the top or bottom edge. The view scrolls while you hold the button.

If the program inside uses the mouse, hold `Shift` while you select. See [Programs that use the mouse](mouse-and-scrolling.md#programs-that-use-the-mouse).

## Copy

Select the text, then either:

- press `Ctrl+Shift+C` or `Ctrl+Insert` (the selection stays), or
- click the right button (the selection is cleared).

In the copied text, a long line that wrapped on screen stays one line. Trailing spaces are removed.

## Paste

Either:

- press `Ctrl+Shift+V` or `Shift+Insert`, or
- click the right button when nothing is selected.

Holding a paste shortcut down pastes only once.

Only text can be pasted. Control characters other than tabs and line breaks are removed from it.

## The question before pasting several lines

When pasted text contains a line break, each line could run as a command as soon as it arrives. Terminal 3000 then asks first, on the bottom row of the pane, on a blue background:

```
Paste 3 lines? Enter = paste, Esc = cancel
```

| To | Do this |
|---|---|
| Paste | Press `Enter` |
| Cancel | Press `Esc` |

Anything else you type also cancels, and is not sent to the program. So does a right-click with nothing selected, or switching to another pane, tab or window. A shortcut for a tab, a pane or the menu cancels the paste and then does what it says.

A single line that ends with a line break is asked about too (`Paste 1 line?`).

You are not asked if the program has turned on *bracketed paste*. Such a program receives the text marked as pasted and handles it itself.

## Programs that copy for you

A program can put text on your clipboard by sending the OSC 52 escape sequence. Terminal 3000 accepts it. A program cannot read your clipboard this way.

Only the program in the focused pane of the window you used last can do this. From any other pane the copy is ignored, and that pane shows `clipboard copy ignored: the pane is not focused` on its bottom row.
