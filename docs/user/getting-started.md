# Getting started

This page shows you how to build Terminal 3000, start it, work with tabs and panes, colour them, use the menus and close it.

## Requirements

- Windows 10 or Windows 11.
- The Cascadia Mono or Consolas font.
- To build it: [`rustup`](https://rustup.rs/) and the MSVC Build Tools.

## Build it

There is no ready-made download yet, so you build the program from its source code. In PowerShell, in the folder with the source, run:

```powershell
cargo build --release
```

`rustup` picks the Rust version the project asks for. The program is written to `target\release\t3k.exe`.

## Start it

```powershell
.\target\release\t3k.exe
```

You can also double-click `t3k.exe` in File Explorer.

The program currently has a console window of its own besides the terminal window:

- If you double-click `t3k.exe`, an extra console window opens. Leave it open. Closing it ends the terminal.
- If you start it from a shell, that shell may wait until you close the terminal.

## What you see

A window with a menu bar and, below it, a tab bar with one tab. Under the tab bar, Windows PowerShell runs in a pane of 120 columns by 30 rows. You can change the shell and hide the menu bar in the [settings file](settings.md).

If you start `t3k.exe` from a shell, the shell in the new window starts in the same folder as that shell. So do the shells of new tabs and panes, whatever folder you have moved to since.

The window title is the title of the program in the focused pane, followed by ` - Terminal 3000`. Until PowerShell sets a title of its own, Windows gives it the full path of `powershell.exe`, so that path is what a new window shows. A pane without any title leaves the window called `Terminal 3000`.

You can move and resize the window as usual. The programs inside are told their new size.

## Tabs and panes

A tab can be split into several panes, each running its own shell. One pane has the focus: what you type goes to it.

| To | Press | Or choose in the menu |
|---|---|---|
| Open a new tab | `Ctrl+Shift+T` | **Tab > New tab** |
| Go to the next or previous tab | `Ctrl+Tab`, `Ctrl+Shift+Tab` | **Tab > Next tab**, **Previous tab** |
| Split the pane to the right | `Ctrl+Shift+E` | **Pane > Split right** |
| Split the pane downwards | `Ctrl+Shift+O` | **Pane > Split down** |
| Move the focus to another pane | `Alt` with an arrow key, or click the pane or its header | **Pane > Focus** |
| Show one pane alone, and back | `Ctrl+Shift+X` | **Pane > Zoom pane** |
| Close the pane | `Ctrl+Shift+W` | **Pane > Close pane** |
| Close the tab with all its panes | `Ctrl+Shift+Q` | **Tab > Close tab** |

See [Keyboard](keyboard.md) for all shortcuts.

A split runs the same shell as the pane you split. A new tab runs the shell of the settings, which is Windows PowerShell unless you change it.

A pane is not split if the result would be too small. The bottom row then says why, for example `the pane is too small to split`. A tab holds at most 64 panes, and the window at most 256.

**Closing a pane or a tab ends the programs in it without asking.** When you close the last pane of a tab, the tab closes. When you close the last tab, the window closes and the program ends.

### The tab bar

The label of a tab is the title that the program in its focused pane has set, or the name of the program, for example `powershell`, if it has set none. A long label is cut off with `…`.

| Mark | Meaning |
|---|---|
| `•` | A pane of this tab, which you are not looking at, has printed something |
| `[Z]` or `Z` | One pane of the tab is zoomed |

When the tabs do not fit, the bar shows some of them, with `‹` and `›` at its ends. When you switch to another tab, the bar scrolls so that you can see it.

The tab you are looking at is brighter than the others and has a coloured mark at its left edge. You can click a tab to show it, close the shown tab with its `×` and open a new one with `+`. See [The tab bar](mouse-and-scrolling.md#the-tab-bar) for the mouse.

### Pane headers and dividers

When a tab has more than one pane, each pane has a header with the title of its program. The header of the focused pane is brighter than the others and has a coloured mark at its left edge, and a thin line frames the pane. A zoomed pane has `[Z]` or `Z` in its header.

You can give a pane a number from 1 to 9 with **Pane > Assign jump slot**. The number appears in its header, and `Alt` with that digit then takes you to the pane, also from another tab. A number belongs to one pane at a time.

With the mouse you can [drag a header](mouse-and-scrolling.md#pane-headers) to move a pane and [drag a divider](mouse-and-scrolling.md#dividers) to resize panes. From the keyboard, `Alt+Shift` with an arrow key moves a divider.

## Colours

You can give a tab or a pane a colour, to tell them apart. The colours are Red, Orange, Yellow, Green, Teal, Blue, Purple, Pink and Gray. **No colour** takes the colour away. A check mark shows the current choice.

| To colour | Do this |
|---|---|
| A tab | Right-click it and choose **Tab colour**, or choose **Tab > Tab colour** in the menu bar for the tab you are in |
| A pane | Right-click its header and choose **Pane colour**, press `Ctrl+Shift+K`, or choose **Pane > Pane colour** in the menu bar |

`Ctrl+Shift+K` opens the colours for the focused pane, below its header, or at its top left corner if it has no header. There is no such shortcut for tabs, but you can [set one](settings.md#command-names).

- A coloured tab is filled with its colour on the tab bar. The colour is paler while another tab is shown. You cannot see it while the tab bar is hidden.
- A coloured pane has its colour in its header, paler when the pane does not have the focus. Its background is lightly tinted too, unless the program in it sets a background colour of its own. Text that has its own background colour keeps it.

A tab and its panes are coloured separately. A pane keeps its colour when you move it. New tabs and panes have no colour.

Colours are not saved. A colour lasts until you close its tab or pane, or end Terminal 3000.

## The menu

The menu bar has these menus:

| Menu | What it holds |
|---|---|
| **File** | New window, Close window, Open settings, Reload settings |
| **Edit** | Copy, Paste |
| **View** | Scrolling through earlier output |
| **Tab** | New, close, rename, colour, next, previous, go to a tab by number |
| **Pane** | Split in four directions, grids, close, zoom, equalize, rename, colour, focus, resize, swap, move, jump slots |

The commands act on the focused pane and its tab. An item shows its shortcut, if it has one. It is greyed when it cannot be used, for example **Zoom pane** in a tab with one pane, or a split when there is no room.

These items are always greyed, because what they do is not there yet: **New window**, **Close window**, **Rename tab**, **Rename pane** and **Move to new window**.

To open the menu from the keyboard, press `Ctrl+Shift+F10`, then use the arrow keys and `Enter`, or the underlined letters. `Alt`, `Alt` with a letter and `F10` do not open it.

If you hide the menu bar with the `menu_bar` setting, the tab bar gets a menu button, `≡`, at its right end. A click on it opens the same menus as one popup below the button. `Ctrl+Shift+F10` opens that popup too, below the tab bar, also when the tab bar is hidden.

### Menus of a tab and of a pane

Click a tab or a pane header with the right button. The menu opens when you release the button.

| Menu | What it holds | What it acts on |
|---|---|---|
| Of a tab | **Rename tab**, **Tab colour**, **New tab**, **Close tab** | The tab you clicked. It need not be the one shown, and the click does not switch to it |
| Of a pane | **Rename pane**, **Pane colour**, **Split right**, **Split down**, **Zoom pane**, **Move**, **Close pane** | The pane of that header. The click also gives it the focus |

**Rename tab** and **Rename pane** are greyed, because renaming is not there yet. **Move** takes the pane to the next or previous tab; both are greyed when there is only one tab.

A pane has a menu only when it has a [header](#pane-headers-and-dividers).

## Run WSL or another shell

A window starts with Windows PowerShell. To have it, and every new tab, run something else, set [`shell` in the settings file](settings.md#shell). To run another shell just once, start it from PowerShell:

| To run | Type |
|---|---|
| Your default WSL distribution | `wsl` |
| A particular distribution | `wsl -d <name>` |
| Command Prompt | `cmd` |
| PowerShell 7, if installed | `pwsh` |

Type `exit` to return to PowerShell.

## Command line options

| Option | What it does |
|---|---|
| `-h`, `--help` | Prints help and exits |
| `-V`, `--version` | Prints the version and exits |

The `dev` commands listed in the help are tools for working on Terminal 3000, not for daily use.

## Close it

Close the window with its close button or `Alt+F4`.

**You are not asked to confirm.** Programs still running in any tab or pane are ended, so save your work first.

If you type `exit` in the shell of a pane, the shell ends but the pane stays, so you can still read and copy the output. Close it with `Ctrl+Shift+W`. See [When the shell ends](troubleshooting.md#when-the-shell-ends).
