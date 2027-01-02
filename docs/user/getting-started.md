# Getting started

This page shows you how to get Terminal 3000, start it, work with tabs, panes and windows, name and colour them, use the menus and close it.

## Requirements

- Windows 10 version 1809 or later, or Windows 11.
- The Cascadia Mono or Consolas font.
- To build it: [`rustup`](https://rustup.rs/) and the MSVC Build Tools.

## Build it

You can [install it](installing.md) with an installer from the releases page, or build the program from its source code. To build it, in PowerShell, in the folder with the source, run:

```powershell
cargo build --release
```

`rustup` picks the Rust version the project asks for. The program is written to `target\release\t3k.exe`.

## Start it

An installed program is in the Start menu as **Terminal 3000**. A program you built you start like this:

```powershell
.\target\release\t3k.exe
```

You can also double-click `t3k.exe` in File Explorer.

When you start it from File Explorer or a shortcut:

- On Windows 11 version 24H2 or later, no extra console window appears.
- On Windows 10 and earlier versions of Windows 11, a console window may appear for a moment. The program leaves it at once, and it closes by itself.

If you start it from a shell as shown above and it is not running yet, that shell waits until you close the terminal.

### Starting it again

Terminal 3000 runs as one program. If it is running and you start `t3k` again, without a command, the running program opens a new window. No second program starts, and a shell you typed it in gets its prompt back. The exception is a running program that is [busy or does not answer](command-line.md#more-than-one-running-program).

The new window uses the settings of the running program. Its shell starts in the folder you started `t3k` from, by the [same rule as for `t3k new-window`](command-line.md#where-the-new-pane-starts).

A Terminal 3000 started as administrator is separate from a normal one. Each user and each Windows sign-in session has its own, too. So `t3k` run as administrator from a pane of the normal terminal opens a window in the administrator's one, or starts it, and the other way round.

## What you see

With [`restore_session`](session.md) on, a start can open the windows you had before. Otherwise you see a window with a menu bar and, below it, a tab bar with one tab. Under the tab bar, Windows PowerShell runs in a pane of 120 columns by 30 rows. You can change the shell and hide the menu bar in the [settings file](settings.md). For a moment after it opens, this window or a [new one](#windows) may show only the dark background of the terminal below the menu bar, until the tab bar and the pane are drawn.

If you start `t3k.exe` from a shell, the shell in its first pane starts in the same folder as that shell, unless the shell's own arguments name another. New tabs, panes and windows [start in the folder of the pane they come from](#where-a-new-tab-or-pane-starts).

The window title is the title of the program in the focused pane, followed by ` - Terminal 3000`. Until the program has set a title of its own, the window shows the name of the program instead, for example `powershell - Terminal 3000` or `pwsh - Terminal 3000`.

You can move and resize the window as usual. The programs inside are told their new size, and their [text is laid out again](mouse-and-scrolling.md#when-a-pane-changes-size).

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

A split runs the same shell as the pane you split. If that pane runs a program instead of a shell, started [from the command line](command-line.md#a-program-instead-of-a-shell), the new pane runs your default shell. A new tab runs the shell of the settings, which is Windows PowerShell unless you change it.

A pane is not split if the result would be too small. The bottom row then says why, for example `the pane is too small to split`. A tab holds at most 64 panes, and all windows together at most 256.

**Closing a pane or a tab ends the programs in it.** Terminal 3000 [asks first](#closing) if one still runs or files are being copied for a pane you close. When you close the last pane of a tab, the tab closes. When you close the last tab, the window closes. The program ends when its last window closes.

### Where a new tab or pane starts

A split, a grid, a new tab or a new [window](#windows) that you open with a shortcut, a menu or the `+` button starts its shell in the current folder of the pane it comes from:

| You open it | The folder comes from |
|---|---|
| With a shortcut, the menu bar, the menu button or `+` | The focused pane |
| With **Split right** or **Split down** in the menu of a pane header | That pane |
| With **New tab** in the menu of a tab | The focused pane of that tab |

Terminal 3000 learns the current folder from the shell, see [Shell integration](settings.md#shell-integration). The folder followed is the one that the shell, or any other program writing to the pane, reported last.

The current folder is not known if the pane has reported none, for example with shell integration off or in a shell that does not report it. It is also not known after a report of a folder that cannot be used, such as a network folder or a folder on another computer. Then the new pane takes the folder that Terminal 3000 told the source pane to start in, if there was one. A remote session that reports nothing changes nothing: the folder your local shell reported last still counts.

With no folder from the source pane, the new shell starts where it otherwise would: in the folder its own arguments name, or else in the folder the running Terminal 3000 was started in. If a [command started it](command-line.md#when-terminal-3000-is-not-running), that is your user profile folder.

The folder of the source pane comes before a folder that the shell's arguments name: `--cd` or `~` of `wsl.exe`, or `-WorkingDirectory` of `pwsh`, in a [profile](settings.md#profiles) for example. A [command](command-line.md#where-the-new-pane-starts) without `--cwd` does it the other way round.

Sometimes the new shell cannot start in the folder. It then starts where it otherwise would, without a message:

- Command Prompt cannot start in a folder inside WSL, unless that folder is on a Windows drive (`/mnt/c/...`).
- A WSL shell cannot start in a folder of another distribution.

A `wsl.exe` shell follows a folder reported from inside a distribution only if it runs the same program with the same arguments as the source pane, or names that distribution itself, as with `-d`. PowerShell and other programs reach such a folder through its `\\wsl.localhost` path.

For example, your default shell is plain `wsl.exe`, and one pane runs `wsl.exe -d Debian`. A split of that pane starts in its folder, because a split runs the same shell. A new tab opened from it runs plain `wsl.exe`, so it does not take the folder and starts your default distribution as usual.

If the folder no longer exists, the shell starts in the default folder, and the [bottom row](troubleshooting.md#messages-on-the-bottom-row) of the pane says so:

```
the folder D:\work\project-a does not exist; started in the default folder
```

### The tab bar

The tab bar and the pane headers use the Segoe UI font of Windows, not the font of the panes. Their size follows the display scaling, not the [text size](mouse-and-scrolling.md#text-size) of the panes.

The label of a tab is the [name](#names) you have given it. A tab without a name shows the title that the program in its focused pane has set, or the name of the program, for example `powershell`, if it has set none. The full path of the program, which Windows gives as its first title, counts as none. A long label is cut off with `…`.

| Mark | Meaning |
|---|---|
| A dot before the label | The tab is not the one you are looking at, and one of its panes has printed something |
| A `!` mark and a bold title, blinking | A pane in the tab [waits for you](claude-code-alerts.md) (amber), or a Claude Code session in it ended in an error (red) |
| A small green dot before the label | A Claude Code session finished and you have not looked at it |
| A small `Z` after the label | One pane of the tab is zoomed. A narrow tab may leave this mark out |
| `ALL` in white on red, before the label | The tab [types in all its panes](#type-in-all-panes). A narrow tab keeps this mark and gives up its label for it |

As you open more tabs, they get narrower. When they cannot get any narrower, the bar shows some of them, with the arrows `‹` and `›` before and after them. A very narrow window has no room for the arrows. When you switch to another tab, the bar scrolls so that you can see it. An arrow turns amber or red when a [tab beyond it needs you](claude-code-alerts.md#where-nothing-shows).

The tab you are looking at is lighter than the others and has a coloured line along its top edge. You can click a tab to show it, close a tab with its `×` and open a new one with `+`. See [The tab bar](mouse-and-scrolling.md#the-tab-bar) for the mouse and for when a tab has a `×`.

### Pane headers and dividers

When a tab has more than one pane, each pane has a header with its [name](#names) or, without one, the title of its program, or the name of the program until it has set a title. A single pane with a name has a header too. The [`pane_header` setting](settings.md#other-settings) changes when there are headers. The header of the focused pane is lighter than the others and has a coloured mark at its left edge, and a thin line frames the pane. A zoomed pane has a small `Z` badge after the label in its header.

You can give a pane a number from 1 to 9 with **Pane > Assign jump slot**. The number appears in a small badge before the label in its header, and `Alt` with that digit then takes you to the pane, also from another tab or [window](#windows). A number belongs to one pane at a time, across all windows. **No slot** in the same menu takes the number away.

A jump shows the tab of the pane and gives the pane the focus. If another pane of that tab is zoomed, the zoom ends. If the pane is in another window, that window comes to the front, and is restored if it was minimized. You can also choose **Pane > Jump to pane**.

With the mouse you can [drag a header](mouse-and-scrolling.md#pane-headers) to move a pane, also into another window, and [drag a divider](mouse-and-scrolling.md#dividers) to resize panes. From the keyboard, `Alt+Shift` with an arrow key moves a divider.

### Type in all panes

With **Tab > Type in all panes**, or `Ctrl+Shift+A`, what you type goes to every pane of the tab at once. Do the same again to turn it off. The menu item has a check mark while it is on, and is greyed when the tab has one pane.

While it is on, the tab and the header of each of its panes are marked `ALL`. The panes have headers then, even if [`pane_header`](settings.md#other-settings) is `"never"`.

| Goes to all panes | Stays with the focused pane |
|---|---|
| Keys that reach the program, `Ctrl+C` among them | Shortcuts and menu commands |
| Text you type or compose with an input method | The mouse: selecting, copying, clicks in a program and the wheel |
| Text you [paste](clipboard-and-selection.md#pasting-into-all-panes) | [Dropped files](dropping-files.md) |
| | A [name](#names) you are typing |
| | Your answer to a question |

Each pane receives a key or a paste in the form its own program asks for. A pane that was scrolled back or had text selected returns to the newest output and loses the selection, as when you type in it.

These panes receive nothing:

- a pane whose program has ended,
- a pane with a question of its own waiting. What you type elsewhere neither answers the question nor removes it.
- a pane through which [files are being sent](dropping-files.md#while-files-are-being-sent).

What you type while the focus is on a pane whose program has ended still goes to the other panes.

Panes that a zoom hides still receive everything.

The setting belongs to one tab, and other tabs are not affected. It stays on while you look at another tab, move the focus or zoom. A new split, or a pane moved into the tab, joins in. A pane moved out of the tab leaves it. It turns off by itself when one pane is left. [Layouts](layouts.md) do not save it.

Because of this command, `Ctrl+Shift+A` does not reach the program. To give the keys back to the program, [remove the shortcut](settings.md#shortcuts) with `"tab.broadcast": []`. You can also give the command another one.

## Windows

You can have several windows. Each has its own tabs and its own menu bar. They all belong to one running program. [Starting `t3k` again](#starting-it-again) opens another one.

| To | Press | Or choose in the menu |
|---|---|---|
| Open a new window | `Ctrl+Shift+N` | **File > New window** |
| Close the window | `Alt+F4`, or click its close button | **File > Close window** |
| Close all windows and end Terminal 3000 | | **File > Exit** |
| Move the pane to a new window | | **Pane > Move > Move to new window** |
| Move the pane to another open window | | **Pane > Move > Move to next window** or **Move to previous window** |
| Put the pane in a chosen place in another window | | [Drag its header](mouse-and-scrolling.md#pane-headers) there |

A new window has one tab with one pane, which runs the shell of the settings. It comes to the front.

**Its size** depends on how you open it:

- A window that you open with **New window** or **Move to new window** opens on the same monitor as the window you opened it from, with as many columns and rows. That counts the whole area of its panes, not only the focused one.
- If that window is maximized, the new one takes the size it had before, and is not maximized.
- If that many columns or rows do not fit on the monitor, the new window gets as many whole ones as fit. A window that would reach past the screen is moved back onto it.
- [`t3k new-window`](command-line.md#new-window), and [starting `t3k` again](#starting-it-again), open a window of the start size, 120 columns by 30 rows.

**Move to new window** takes the focused pane out of its tab and puts it into a window of its own. The program in it goes on running. The pane keeps its output and history, its name, its colour and its [jump slot](#pane-headers-and-dividers). A tab that is left without panes closes. The item is greyed when the pane is the only one in its window.

**Move to next window** and **Move to previous window** put the focused pane into a new tab of another window that is already open. The windows count in the order they were opened: after the last comes the first, and before the first comes the last. The new tab is at the end of the tab bar, and that window comes to the front, restored if it was minimized. The program in the pane goes on running. The pane keeps its output and history, its name, its colour and its jump slot. If the pane was zoomed, the zoom ends. A tab that is left without panes closes, and so does a window that is left without panes, without asking. Both items are greyed when only one window is open.

Closing a window ends the programs in it. The other windows stay. The program ends when you close the last window. See [Closing](#closing).

[Jump slots](#pane-headers-and-dividers) work across windows. A name you are typing is kept when you switch to another window, and a waiting question is removed, as when you switch to another program.

## Names

You can give a tab or a pane a name of your own, to tell them apart.

| To rename | Do this |
|---|---|
| A tab | Press `Ctrl+Shift+F2`, double-click the tab, choose **Rename tab** in its right-click menu, or choose **Tab > Rename tab** in the menu bar |
| A pane | Press `Ctrl+Shift+R`, double-click its header, choose **Rename pane** in the header's right-click menu, or choose **Pane > Rename pane** in the menu bar |

You type the name in place: in the tab on the tab bar, or in the header of the pane. The field starts with the name the tab or pane already has, with the cursor at its end. It is empty if there is no name yet. A name can be up to 60 characters long. Characters are counted as Unicode code points, so some emoji count as more than one.

| To | Do this |
|---|---|
| Keep the name | Press `Enter` |
| Leave the name as it was | Press `Esc` |
| Remove the name | Delete all the text, or leave only spaces, and press `Enter` |

The name is also kept when you click anywhere else in the window below the menu bar, choose a command in a menu, switch to another window or scroll the tab bar. Such a click or command then does what it usually does. There is one exception: if the tab bar or the header was shown only for typing and goes away, the click does nothing else, because what you aimed at has moved. A click on a tab bar that stays in place still counts.

While you type, the program in the pane receives no keys, and the shortcuts of Terminal 3000 do nothing. See [Typing a name](keyboard.md#typing-a-name) for the keys that work in the field.

- A named tab shows its name in place of the title of the program. A named pane shows its name in its header. The two are separate: the name of a pane does not appear on its tab.
- The window title does not use these names. It still shows the title of the program, or the name of the program.
- A pane keeps its name when you move it.
- Choosing **Rename tab** for a tab that is not shown switches to that tab first.
- With `tab_bar` set to `auto` and only one tab, the tab bar appears while you type the name of the tab and then goes away. The name shows once there is a second tab.
- With `pane_header` set to `auto` and only one pane, the header appears while you type. It stays if the pane has a name.
- With `pane_header` set to `never` you cannot rename panes. **Rename pane** is greyed, and `Ctrl+Shift+R` shows `pane headers are off (pane_header: never): nowhere to type a name`.
- If the window is too small for the field, the bottom row says `there is no room to type the name`.

A name lasts until you close its tab or pane, or end Terminal 3000. To keep names, save a [layout](layouts.md) or turn on [restoring the session](session.md).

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

A colour lasts until you close its tab or pane, or end Terminal 3000. To keep colours, save a [layout](layouts.md) or turn on [restoring the session](session.md).

## Fonts and prompt symbols

Panes use Cascadia Mono, or Consolas where Cascadia Mono is not installed. You can choose another font of fixed width with the [`font_family` setting](settings.md#font_family), and change the [size of the text](mouse-and-scrolling.md#text-size). The [`colors` setting](settings.md#colors) changes the colours of the panes.

Terminal 3000 draws these Powerline characters itself, so you see them whatever fonts you have. Prompts such as starship, oh-my-posh and powerlevel10k use them.

| Characters | What they are |
|---|---|
| `U+E0B0` to `U+E0BF` | The separators between the parts of a prompt: arrows, rounded ends and slants. The filled ones join the cell beside them |
| `U+E0A0` | The branch symbol |
| `U+E0A1` | The line number symbol, “LN” |
| `U+E0A2` | A closed padlock |
| `U+E0A3` | The column number symbol, “CN” |

Other prompt symbols, such as Nerd Font icons for file types, need a font. If neither the font of the pane nor the font that Windows offers in its place has a symbol, it shows as [an empty box](troubleshooting.md#boxes-in-my-prompt).

## The menu

The menu bar has these menus:

| Menu | What it holds |
|---|---|
| **File** | New window, Close window, Open settings, Reload settings, [Exit](#closing) |
| **Edit** | Copy, Paste, [Find](searching.md) |
| **View** | [Zoom in, zoom out, reset zoom](mouse-and-scrolling.md#text-size), scrolling through earlier output |
| **Tab** | New, close, rename, colour, [type in all panes](#type-in-all-panes), next, previous, go to a tab by number |
| **Pane** | Split in four directions, grids, close, zoom, equalize, rename, colour, focus, resize, swap, move, jump slots, [next waiting pane](claude-code-alerts.md#next-waiting-pane), [dismiss alert](claude-code-alerts.md#dismiss-alert), [cancel copying or sending](dropping-files.md#progress-and-cancelling), [ask again about the far end](dropping-files.md#remote-sessions) |
| **Help** | [About Terminal 3000](#about-terminal-3000) |

The commands act on the focused pane and its tab. An item shows its shortcut, if it has one. It is greyed when it cannot be used, for example **Zoom pane** in a tab with one pane, or a split when there is no room.

To open the menu from the keyboard, press `Ctrl+Shift+F10`, then use the arrow keys and `Enter`. Inside an open menu you can also press the underlined letter of an item. `Alt`, `Alt` with a letter and `F10` do not open it.

If you hide the menu bar with the `menu_bar` setting, the tab bar gets a menu button, `≡`, at its right end. A click on it opens the same menus as one popup below the button. `Ctrl+Shift+F10` opens that popup too, below the tab bar, also when the tab bar is hidden.

### About Terminal 3000

**Help > About Terminal 3000** opens a small window with the logo, the version and the [console host in use](console-host.md#see-which-one-is-in-use), a one-line description, the licence and copyright, the address of the project and an **OK** button. Click the address with the mouse to open it in your browser.

The window opens over the middle of the window you asked from. It does not block your terminals. To close it, click **OK** or its close box, or press `Enter` or `Esc` while it has the focus.

There is one such window for the whole program. If you ask again, from this window or another, it moves over the window you asked from and comes to the front. It closes when the window you last asked from closes.

The command is `help.about`. It has no shortcut unless you [give it one](settings.md#command-names).

### Menus of a tab and of a pane

Click a tab or a pane header with the right button. The menu opens when you release the button.

| Menu | What it holds | What it acts on |
|---|---|---|
| Of a tab | **Rename tab**, **Tab colour**, **New tab**, **Close tab** | The tab you clicked. It need not be the one shown, and the click does not switch to it. **Rename tab** does |
| Of a pane | **Rename pane**, **Pane colour**, **Split right**, **Split down**, **Zoom pane**, **Move**, **Close pane** | The pane of that header. The click also gives it the focus |

See [Names](#names) for renaming. **Move** takes the pane to the next or previous tab; both are greyed when there is only one tab.

A pane has a menu only when it has a [header](#pane-headers-and-dividers).

## Run WSL or another shell

The first pane, every new tab and every new window run Windows PowerShell. To have them run something else, set [`shell` in the settings file](settings.md#shell), for example to `"wsl"`, `"cmd"` or another [profile name](settings.md#built-in-profiles). To run another shell just once, start it from PowerShell:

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

The commands `split`, `new-tab`, `new-window`, `focus`, `open` and `save-layout` control Terminal 3000. `new-window`, `new-tab` and `open` start it if it is not running. See [Control from the command line](command-line.md) and [Layouts](layouts.md).

The `dev` commands listed in the help are tools for working on Terminal 3000, not for daily use.

## Closing

Close a window with its close button, `Alt+F4` or **File > Close window**. This closes that window only. The program ends when you close the last window. **File > Exit** closes every window at once and ends the program. To close a tab or a pane, see [Tabs and panes](#tabs-and-panes).

Closing ends the programs in what you close and cancels copies and [sends](dropping-files.md#sending-files-through-a-session) of dropped files, so Terminal 3000 asks first if a program still runs or files are being copied or sent. The shell of a pane counts as such a program, so a pane that only shows a prompt is asked about too.

| You close | You are asked if |
|---|---|
| A pane | Its program still runs, or files are being copied or sent for it |
| A tab, also the last one | A program in the tab still runs, or files are being copied or sent for one of its panes |
| A window | A program in any tab of that window still runs, or files are being copied or sent for one of its panes |
| All windows, with **File > Exit** | A program in any window still runs, or files are being copied or sent for any pane |

This holds however you close: with a shortcut, a menu, the `×` of a tab or a middle click on a tab. A pane whose program has ended, or that has failed, closes at once, unless files are being copied or sent for it.

Signing out of Windows or shutting it down does not ask.

To have your windows, tabs and panes back at the next start, turn on [restoring the session](session.md). With several windows, end Terminal 3000 with **File > Exit**, so that all of them are saved.

To close everything at once, without questions, set [`confirm_close`](settings.md#other-settings) to `"never"`.

### The question before closing

The question is on the bottom row of a pane, on a blue background. When you close a pane, it is on that pane. When you close a tab or a window, it is on the pane of that window that has the focus. For **Exit** there is one question for everything, on the focused pane of the window where you chose it. Only keys typed in that window answer it. The question for a tab gives the number of the tab and its name, or the title it shows if it has no name. For example:

```
Close tab 2 "build" and end 3 programs? Enter = close, Esc = keep
```

The question for **File > Exit** counts the programs of all windows, for example `Exit and end 5 programs? Enter = close, Esc = keep`.

If a copy would be cancelled, the question says so, for example:

```
A copy to project-a is running. Close and cancel it? Enter = close, Esc = keep
Close tab 2 "build", end 3 programs and cancel a copy to project-a? Enter = close, Esc = keep
```

While files are being sent, the question says so, and still says that programs would end:

```
Close this pane? Its program is still running. Files are being sent and would be cancelled. Enter = close, Esc = keep
Close tab 2 and end 3 programs? Files are being sent and would be cancelled. Enter = close, Esc = keep
Close the window and end 3 programs? Files are being sent and would be cancelled. Enter = close, Esc = keep
Exit and end 3 programs? Files are being sent and would be cancelled. Enter = close, Esc = keep
```

If copies run too, the longest wording adds `Copies would be cancelled too.` A narrower pane gets shorter wordings, which still say that the send would be cancelled, such as:

| Wording starts with | When |
|---|---|
| `Close and cancel the send?` | A pane on the screen or the window, with no program to end |
| `Close hidden, cancel send?` | A pane that is not on the screen |
| `Close tab, cancel send?` | A tab |
| `Exit, cancel send?` | **Exit**, with no program to end |
| `Close, end program, cancel send?` or `Close, end programs, cancel send?` | With programs to end. `Close hidden`, `Close tab` or `Exit` can stand in place of `Close` |

In a narrower pane still, they are `Close, stop send? Enter/Esc` and, with programs to end, `Close and end all? Enter/Esc`.

| To | Do this |
|---|---|
| Close, and cancel the copy if there is one | Press `Enter` |
| Keep it open | Press `Esc` |

These also keep it open and remove the question:

- Any other key, or typed text. That includes `Shift+Enter`, `Ctrl+Enter` and `Alt+Enter`. The program does not receive it. A shortcut for copying, pasting or scrolling only removes the question.
- A click in the window below the menu bar. The click then does what it usually does.
- Switching to another window.
- Another command, from a menu or with a shortcut for a window, a tab, a pane, the menu or the settings. The command then runs.

The key you answer with is not sent to the program. Turning the mouse wheel leaves the question in place. So does asking to close the same thing again: it is not taken as a yes.

If what the question asks about changes while it waits, for example because a program it counted ends, or a copy starts or ends, the question is asked again about what is there now, and an `Enter` you had already pressed does not close anything. It stays until you answer it, also if nothing is left to end or cancel by then. It can then be just `Close this pane?` or `Close the window?` with the keys. It goes away by itself only if the tab or pane it is about is gone.

If the window is minimized when you ask to close it, it is restored so that you can see the question. If you are [typing a name](#names), the name is kept first, and the question uses it.

See [Questions](troubleshooting.md#questions) for all the wordings.

If you type `exit` in the shell of a pane, the shell ends but the pane stays, so you can still read and copy the output. Close it with `Ctrl+Shift+W`. With [`close_on_exit`](settings.md#other-settings) set to `"success"`, a pane whose shell ends with exit code 0 closes by itself, with a few exceptions. See [When the shell ends](troubleshooting.md#when-the-shell-ends).
