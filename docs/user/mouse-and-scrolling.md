# Mouse and scrolling

This page shows you how to look at earlier output and how the mouse behaves in programs that use it.

## Scroll back

Each pane keeps the last 5,000 lines that have scrolled off its screen. You can change the number with the [`scrollback` setting](settings.md#other-settings).

| To | Do this |
|---|---|
| Scroll a few lines | Turn the mouse wheel or swipe on the touchpad |
| Scroll one page back or forward | `Shift+PageUp` or `Shift+PageDown` |
| Go to the oldest line | `Ctrl+Shift+Home` |
| Go back to the newest line | `Ctrl+Shift+End`, or just type |

The wheel follows the number of lines you have set in the Windows mouse settings, including one screen at a time.

With several panes, the wheel scrolls the pane under the pointer, and a click gives a pane the focus. The scroll shortcuts act on the focused pane.

## Full-screen programs

Editors, pagers and similar programs often switch to a separate full screen that has no history. While such a program runs:

- the scroll shortcuts above are sent to the program,
- the wheel usually works as the up and down arrow keys, unless the program reads the mouse itself or turns this off.

## Programs that use the mouse

Some programs ask for the mouse. Clicks, drags and the wheel then go to the program, not to Terminal 3000.

Hold `Shift` to use the mouse for the terminal again:

| Do this | What happens |
|---|---|
| `Shift`+drag | Select text |
| `Shift`+right-click | Copy the selection, or paste if nothing is selected |
| `Shift`+wheel | Scroll back. This does nothing in a full-screen program |

`Shift` also extends an existing selection. If your `Shift`+drag stretches an old selection instead of starting a new one, click once without `Shift` first. The program receives that click.

## The right and middle buttons

When no program uses the mouse, a right-click [copies or pastes](clipboard-and-selection.md). The middle button does nothing.
