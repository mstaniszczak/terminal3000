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

Selected text swaps its text and background colours. You can [choose colours for it](settings.md#colors) instead.

If the program inside uses the mouse, hold `Shift` while you select. See [Programs that use the mouse](mouse-and-scrolling.md#programs-that-use-the-mouse).

A `Ctrl`+click on a web address does not select: it [opens the link](mouse-and-scrolling.md#links).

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

## Stop a large paste

A large paste takes a while to reach the program, and keys you type meanwhile wait until all of it is sent. `Ctrl+C` does not wait: the rest of the paste is dropped, and `Ctrl+C` goes to the program.

Keys that you typed after the paste and before `Ctrl+C` are not dropped. They arrive in order, after the cut text. So an `Enter` that you pressed before `Ctrl+C` can still run the cut command.

What was already handed to the shell cannot be taken back, so the program can still receive some of the text. With [bracketed paste](#the-question-before-pasting-several-lines), the program is still told where the paste ends.

The pane says how much was sent, for example `paste interrupted: 1.0 of 8.0 MB were sent`. For a paste under 0.1 MB it counts bytes: `paste interrupted: 10 of 112 bytes were sent`. If all of the paste has been handed over already, there is nothing to drop and no message.

## The question before pasting several lines

When pasted text contains a line break, each line could run as a command as soon as it arrives. Terminal 3000 then asks first, on the bottom row of the pane, on a blue background:

```
Paste 3 lines? Enter = paste, Esc = cancel
```

| To | Do this |
|---|---|
| Paste | Press `Enter` alone |
| Cancel | Press `Esc` |

Anything else you type also cancels, and is not sent to the program. That includes `Enter` together with `Shift`, `Ctrl`, `Alt` or `Win`. So does a right-click with nothing selected, or switching to another pane, tab or window. A shortcut for a tab, a pane or the menu cancels the paste and then does what it says.

A single line that ends with a line break is asked about too (`Paste 1 line?`).

You are not asked if the program has turned on *bracketed paste*. Such a program receives the text marked as pasted and handles it itself.

### Pasting into all panes

In a tab that [types in all its panes](getting-started.md#type-in-all-panes), a paste goes to all of them. If at least one of them would run the lines, you are asked once, in the pane you paste in:

```
Paste 3 lines into 2 panes? Enter = paste, Esc = cancel
```

The number counts the panes that receive the text. In a narrow pane the question is shorter. You answer it as above. Turning **Type in all panes** off also cancels it.

One paste into several panes has a limit: the size of the text times the number of panes can be at most 32 MiB. Over that, nothing is pasted and the pane shows `paste failed: ... is more than the limit ...`.

## Programs that copy for you

A program can put text on your clipboard by sending the OSC 52 escape sequence. Terminal 3000 accepts it. A program cannot read your clipboard this way.

Only the program in the focused pane of the window that has the keyboard focus can do this. Otherwise the copy is ignored, your clipboard stays as it was, and the pane says why on its bottom row:

| Message | Where the program is |
|---|---|
| `clipboard copy ignored: the pane is not focused` | In a pane that is not the focused one of its window |
| `clipboard copy ignored: the window is not active` | In the focused pane of a window you are not in, for example while you work in another application |
