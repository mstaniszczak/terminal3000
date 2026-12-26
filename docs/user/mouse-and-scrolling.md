# Mouse and scrolling

This page shows you how to use the mouse on the tab bar, pane headers and dividers, how to look at earlier output, and how the mouse behaves in programs that use it.

## The tab bar

| To | Do this |
|---|---|
| Show a tab | Press the left button on it |
| [Rename](getting-started.md#names) a tab | Double-click it |
| Close a tab with all its panes | Click the tab with the middle button, or click its `×` |
| Open a new tab | Click `+` |
| Open the menu of a tab | Click the tab with the right button |
| Open the main menu, when the menu bar is hidden | Click `≡` at the right end of the bar |
| See tabs that do not fit | Click `‹` or `›`, or turn the wheel over the bar |

Closing a tab ends the programs in it. Terminal 3000 [asks first](getting-started.md#closing) if one still runs. Closing the only tab closes the window. Closing the last window ends Terminal 3000.

The tab you are looking at shows its `×` all the time, unless the window is extremely narrow. Another tab shows its `×` only while the pointer is over it, and only if the tab is wide enough. When many tabs share the bar, only the shown tab has one. A click on the `×` of another tab closes that tab without showing it first.

A double click on a tab shows it and starts renaming it. It does not close the tab, also when the first click makes the `×` appear under the pointer.

The bar highlights what is under the pointer: a tab other than the shown one, the `×` of a tab, a button, or an arrow that can scroll. Nothing is highlighted while you drag.

See [Menus of a tab and of a pane](getting-started.md#menus-of-a-tab-and-of-a-pane) for what the menu of a tab holds.

The arrows and the wheel scroll the bar by one tab per click or wheel notch. They do not change which tab is shown.

## Pane headers

A click on a [header](getting-started.md#pane-headers-and-dividers), with any button, gives its pane the focus. A click with the right button also opens the [menu of the pane](getting-started.md#menus-of-a-tab-and-of-a-pane).

A double click on a header with the left button [renames the pane](getting-started.md#names).

To move a pane, drag its header with the left button and let go where you want the pane:

| Let go | What happens |
|---|---|
| On the middle of another pane | The two panes change places |
| Near an edge of another pane | The pane moves to that side of the other pane |
| On another tab in the tab bar | The pane moves into that tab, to the right of the pane that has the focus there, and the tab is shown |

"Near an edge" means within a quarter of the width or height of that pane. While you drag, an outline shows where the pane will land. Letting go anywhere else, for example on the pane itself, moves nothing.

If there is no room for the pane, there is no outline. Letting go there moves nothing, and a [message](troubleshooting.md#messages-on-the-bottom-row) on the bottom row says why.

If you move the only pane out of a tab, that tab closes; a single pane has a header to drag only when [`pane_header`](settings.md) is `always`, or when it is `auto` and the pane has a [name](getting-started.md#names). In a zoomed pane, you can drag the header only to another tab. You can turn the wheel over the tab bar while you drag, to reach a tab that does not fit; then move the pointer onto it.

A press becomes a drag only when the pointer moves further than the drag distance of Windows, a few pixels.

## Dividers

To resize panes, drag the line between them with the left button. You can grab the line itself, the blank strip a pane may leave just before it, or the pixel next to it, and the pointer changes to a resize arrow there. The panes are resized while you drag, in whole characters.

A divider stops when a pane would get smaller than 10 columns or 3 rows. A pane that is already smaller than that does not get any smaller.

A zoomed pane has no dividers.

## When a drag is cancelled

A drag of a header or a divider ends if the window loses the focus, or if a tab or a pane is opened, closed, moved, zoomed or switched to while you hold the button, for example with a shortcut, or if the settings are reloaded. A header you were dragging then moves nowhere. A divider stays where you had dragged it.

`Esc` does not cancel a drag. To give up moving a pane, let go on the pane itself.

## The tab bar, headers and programs

Clicks on the tab bar and on headers are never sent to a program, and neither is a left-button drag of a divider. A drag that starts inside a pane stays with that pane, also when the pointer passes over the bar, a header or a divider.

## Files from other programs

Drag files onto a pane to copy them into the folder of its shell, or to type their paths there. See [Dropping files](dropping-files.md).

## Scroll back

Each pane keeps the last 5,000 lines that have scrolled off its screen. You can change the number with the [`scrollback` setting](settings.md#other-settings).

| To | Do this |
|---|---|
| Scroll a few lines | Turn the mouse wheel or swipe on the touchpad |
| Scroll one page back or forward | `Shift+PageUp` or `Shift+PageDown` |
| Go to the oldest line | `Ctrl+Shift+Home` |
| Go back to the newest line | `Ctrl+Shift+End`, or just type |

The wheel follows the number of lines you have set in the Windows mouse settings, including one screen at a time.

With several panes, the wheel scrolls the pane under the pointer, and a click gives a pane the focus. Over the tab bar, the wheel scrolls the bar instead. The scroll shortcuts act on the focused pane.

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

In a pane where no program uses the mouse, a right-click [copies or pastes](clipboard-and-selection.md) and the middle button does nothing. For the right and middle buttons on a tab, see [The tab bar](#the-tab-bar), and for the right button on a header, see [Pane headers](#pane-headers).
