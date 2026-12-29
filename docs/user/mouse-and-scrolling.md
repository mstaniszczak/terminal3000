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

Closing a tab ends the programs in it. Terminal 3000 [asks first](getting-started.md#closing) if one still runs or files are being copied for a pane of the tab. Closing the only tab closes the window. Closing the last window ends Terminal 3000.

The tab you are looking at shows its `×` all the time, unless the window is extremely narrow. Another tab shows its `×` only while the pointer is over it, and only if the tab is wide enough. When many tabs share the bar, only the shown tab has one. A click on the `×` of another tab closes that tab without showing it first.

A double click on a tab shows it and starts renaming it. It does not close the tab, also when the first click makes the `×` appear under the pointer.

The bar highlights what is under the pointer: a tab other than the shown one, the `×` of a tab, a button, or an arrow that can scroll. Nothing is highlighted while you drag.

See [Menus of a tab and of a pane](getting-started.md#menus-of-a-tab-and-of-a-pane) for what the menu of a tab holds.

The arrows and the wheel scroll the bar by one tab per click or wheel notch. They do not change which tab is shown.

## Pane headers

A click on a [header](getting-started.md#pane-headers-and-dividers), with any button, gives its pane the focus. A click with the right button also opens the [menu of the pane](getting-started.md#menus-of-a-tab-and-of-a-pane).

A double click on a header with the left button [renames the pane](getting-started.md#names).

To move a pane, drag its header with the left button and let go where you want the pane. You can drop it in the same window or in [another window](getting-started.md#windows) of Terminal 3000:

| Let go | What happens |
|---|---|
| On the middle of another pane | The two panes change places, also between two windows |
| Near an edge of another pane | The pane moves to that side of the other pane |
| On a tab in a tab bar, other than the tab the pane is in | The pane moves into that tab, to the right of the pane that has the focus there, and the tab is shown |
| Elsewhere on the tab bar of another window | The pane moves into a new tab at the end of that bar |

"Near an edge" means within a quarter of the width or height of that pane, its header included. In another window you can drop on the panes of the tab it shows.

While you drag, an outline shows where the pane will land, in the window under the pointer. The pointer is the Windows "move" pointer over a place that can take the pane, and the "not allowed" pointer elsewhere.

Over a zoomed pane of another window, the outline covers the whole pane, near an edge as in the middle. The drop ends the zoom: from the middle the two panes change places, and from near an edge your pane goes to that side.

Letting go anywhere else moves nothing: on the pane itself, on the title bar, menu bar or border of a window, or outside the windows of Terminal 3000. It also includes a part of a window that a window of another program covers. With only one window open, the outline and the pointer can still show a place there while you drag, but letting go moves nothing. You cannot make a new window by dragging; use [**Move to new window**](getting-started.md#windows).

If there is no room for the pane, there is no outline, and letting go there moves nothing. In the window the pane is in, a [message](troubleshooting.md#messages-on-the-bottom-row) on the bottom row then says why. Over another window, there is no message.

The program in a moved pane goes on running. The pane has the focus where it lands, and if that is another window, that window comes to the front. A zoom in the tab where it lands ends.

If you move the only pane out of a tab, that tab closes. A window left without tabs closes too, without asking. When two panes change places, no tab or window closes.

A single pane has a header to drag only when [`pane_header`](settings.md) is `always`, or when it is `auto` and the pane has a [name](getting-started.md#names). A zoomed pane can be dragged only to another tab or into another window.

While you drag, you can turn the wheel over the tab bar of the window the pane is in, to reach a tab that does not fit; then move the pointer onto it.

A press becomes a drag only when the pointer moves further than the drag distance of Windows, a few pixels.

## Dividers

To resize panes, drag the line between them with the left button. You can grab the line itself, the blank strip a pane may leave just before it, or the pixel next to it, and the pointer changes to a resize arrow there. The panes are resized while you drag, in whole characters. See [what happens to their text](#when-a-pane-changes-size).

A divider stops when a pane would get smaller than 10 columns or 3 rows. A pane that is already smaller than that does not get any smaller.

A zoomed pane has no dividers.

## When a drag is cancelled

A drag of a header or a divider ends if the window loses the focus, or if a tab or a pane in that window is opened, closed, moved, zoomed or switched to while you hold the button, for example with a shortcut, or if the settings are reloaded. A header you were dragging then moves nowhere. A divider stays where you had dragged it.

`Esc` cancels a drag of a header: nothing moves, and the program does not receive the key. This counts only once the press has become a drag. Before that, `Esc` does what it usually does.

`Esc` does not cancel a drag of a divider.

## The tab bar, headers and programs

Clicks on the tab bar and on headers are never sent to a program, and neither is a left-button drag of a divider. A drag that starts inside a pane stays with that pane, also when the pointer passes over the bar, a header or a divider.

## Files from other programs

Drag files onto a pane to copy them into the folder of its shell, to send them through a session, or to type their paths there. See [Dropping files](dropping-files.md).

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

To find text in the scrollback, see [Searching](searching.md).

## Text size

You can make the text of the panes larger or smaller while Terminal 3000 runs. This is called zooming here. It is not the same as **Zoom pane**, which shows one pane alone.

| To | Do this |
|---|---|
| Make the text larger | Turn the wheel up over a pane with `Ctrl` held, press `Ctrl+=`, or choose **View > Zoom in** |
| Make the text smaller | Turn the wheel down with `Ctrl` held, press `Ctrl` with keypad `-`, or choose **View > Zoom out** |
| Go back to the size in the settings | Press `Ctrl+0`, or choose **View > Reset zoom** |

- One press or one notch of the wheel is one step of 1 point. The sizes run from 6 to 72 points; at an end nothing happens.
- The size at start is the [`font_size` setting](settings.md#other-settings), 11 points unless you change it.
- A zoom applies to all panes, tabs and windows, new ones too. It is not saved: after a restart you have the size of the settings again.
- The window keeps its size. The panes get other numbers of columns and rows, and their programs are told, as [when a pane changes size](#when-a-pane-changes-size). Panes of hidden tabs follow when you show the tab.
- The tab bar, the pane headers and the [search bar](searching.md) keep their size.

**The wheel with `Ctrl`** zooms over the text of a pane and over its search bar, also in a program that uses the mouse or the full screen; the program gets nothing. It zooms also when `Shift`, `Alt` or `Win` is held with `Ctrl`. Over the tab bar the wheel still scrolls the tabs, and over a pane header it does nothing. It answers no question and does not end the typing of a name. You cannot give this to another action.

**Large text and new windows.** A new window that would not fit on the screen opens with fewer columns and rows. With a `font_size` above 11, or with a [`font_family`](settings.md#font_family) set, this holds for the first window too.

## When a pane changes size

A pane changes size when you resize the window, drag a divider, split or close a pane, zoom one, or change the [text size](#text-size). The program in it is told the new size, and the text that is already there is laid out again:

- The line at the top of the screen stays at the top.
- In a narrower pane, a long line wraps onto more rows, downward. In a wider pane it joins up again. A line whose beginning has already scrolled off the screen stays split at that point.
- A taller pane gets empty rows at the bottom. Lines that have scrolled off the screen are not brought back down. Scroll up to see them.
- In a shorter or narrower pane, lines leave at the top for the scrollback only when the text no longer fits.
- Rows below the cursor count too. The cursor always stays on the screen, and what then still does not fit below it is dropped.
- If you have scrolled up, the line at the top of what you see stays there.
- If the number of columns changes, a selection is lost.

While a [full-screen program](#full-screen-programs) runs, the screen behind it is kept. It is laid out when you leave the program, for the size the pane has then. Rows below the cursor that did not fit at a smaller size in between are not brought back.

## Full-screen programs

Editors, pagers and similar programs often switch to a separate full screen that has no history. While such a program runs:

- the scroll shortcuts above are sent to the program,
- the wheel usually works as the up and down arrow keys, unless the program reads the mouse itself or turns this off.

## Programs that use the mouse

Some programs ask for the mouse. Clicks, drags and the wheel then go to the program, not to Terminal 3000. A [`Ctrl`+click on a link](#links) and the [wheel with `Ctrl`](#text-size) are the exceptions.

Hold `Shift` to use the mouse for the terminal again:

| Do this | What happens |
|---|---|
| `Shift`+drag | Select text |
| `Shift`+right-click | Copy the selection, or paste if nothing is selected |
| `Shift`+wheel | Scroll back. This does nothing in a full-screen program |

`Shift` also extends an existing selection. If your `Shift`+drag stretches an old selection instead of starting a new one, click once without `Shift` first. The program receives that click.

## Links

Hold `Ctrl` and put the pointer on a web address in a pane. The whole address is underlined and the pointer becomes a hand. `Ctrl`+click opens it in your default browser.

- The browser opens when you let go of the button. If you let go away from where you pressed, further than Windows counts as a drag, nothing opens.
- The click does not start or change a selection. It gives the pane the focus.
- `Ctrl` must be alone: with `Shift`, `Alt` or `Win` nothing is offered. So `AltGr` does not underline anything.
- Without `Ctrl` the mouse works as before.
- It also works when you have scrolled back.

In a program that uses the mouse, a `Ctrl`+click on a link opens it, and the program gets neither the press nor the release. Every other click goes to the program as usual.

### What counts as a link

| | |
|---|---|
| Schemes | Only `http://` and `https://`, in any letter case, followed by a host. `http://` alone is not a link, and neither is an address glued to a letter `A` to `Z` or a digit before it |
| Where it ends | At a space, or at one of `<` `>` `"` `{` `}` `\|` `\` `^` and the backtick. Signs outside ASCII, such as curly quotes, end it too; letters and digits of any language do not |
| Punctuation at the end | `.` `,` `;` `:` `!` `?` `'` at the end are left out |
| Brackets | `(…)` and `[…]` inside the address stay. A `)` or `]` that was not opened inside it ends it |
| Long lines | An address that the terminal wrapped onto the next row is one link. One that is broken by a real line break is not joined |
| Length | Up to 2048 characters. A longer one is not offered, not even in part |

Some addresses are not offered, because what you see may not be what would open:

- one with an invisible character in it, such as a zero-width space or a character that changes the direction of text,
- a written address that runs straight into a link set by a program, so that the two read as one.

A row that shows a [message of Terminal 3000](troubleshooting.md#messages-on-the-bottom-row) offers no links, and neither does the part of a pane under the [search bar](searching.md).

### Links set by programs

Some programs make a piece of text into a link, so that the text need not show the address (the escape sequence `OSC 8`). `Ctrl`+click opens these too, if the target is an `http` or `https` address. Other targets, such as `file:` or `mailto:`, offer nothing, whatever the text says.

While you hold `Ctrl` over such a link, a row of the pane shows **the address that would open**. Read it before you click.

- The row is the bottom one. If the pointer, a message or the search bar is there, another free row near the top or bottom is used. A pane with no free row shows no address.
- A long address is shortened with `…`, so that the host stays.
- A user name written before the host is shown as `…@`.

An address that is written out in the text shows nothing extra.

### Limits of links

- There is no command to copy the address of a link. Select the text and [copy](clipboard-and-selection.md#copy) it. For a link set by a program this copies the text, not the target.
- Host names with letters outside ASCII are shown as written. Look closely: some letters look like others.
- Over a window of Terminal 3000 that does not have the keyboard, the underline can stay after you let go of `Ctrl`, until you move the pointer.

If a link cannot be opened, see [Messages on the bottom row](troubleshooting.md#messages-on-the-bottom-row).

## The right and middle buttons

In a pane where no program uses the mouse, a right-click [copies or pastes](clipboard-and-selection.md) and the middle button does nothing. For the right and middle buttons on a tab, see [The tab bar](#the-tab-bar), and for the right button on a header, see [Pane headers](#pane-headers).
