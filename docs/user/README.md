# Terminal 3000 user documentation

This page tells you what Terminal 3000 is, what you can do with it today, and where to read more.

Terminal 3000 (`t3k.exe`) is a light, fast, native terminal for Windows. It runs your shell, and the programs you start from it, in its own windows. "Terminal 3000" and `t3k` are working names.

This documentation describes the current development version. Anything that is not described here is not there yet. A released version can be older than these pages.

## What you get today

A window with a menu bar and a tab bar. It opens with one tab of one pane running Windows PowerShell. From the keyboard or the menu you can open more tabs, split them into panes, type in all panes of a tab at once and open more windows. With the mouse you can also switch, open and close tabs, move panes and resize them. You can give tabs and panes names and colours. In each pane you can type and paste, select and copy text with the mouse, scroll back through earlier output, and use the mouse in programs that support it. `Ctrl`+click opens a web link, and you can zoom the text and search the scrollback. You can drag files onto a pane to copy them into the folder of its shell, to send them through a session such as `ssh` to the shell at the other end, or to type their paths there. A settings file lets you change the shell, the shortcuts, the font and colours of the panes and a few other things. Once `t3k hooks install --apply` has added its hooks to Claude Code, tabs and pane headers show when a session waits for you, failed or finished. One key takes you to the next pane that waits, the taskbar button flashes for a window in the background, and other programs can ask for you with a notification. It runs as one program: starting it again opens a new window. From the command line, you and your scripts can open panes, tabs and windows, move the focus, and save your windows as a layout and open them again. It can also restore at the next start what you had open. Some of these commands also start the terminal.

## Pages

| Page | What it covers |
|---|---|
| [Installing](installing.md) | The installer, upgrading, uninstalling and what stays |
| [Getting started](getting-started.md) | Build, start, tabs, panes and windows, names, colours, menus, About, close |
| [Keyboard](keyboard.md) | Shortcuts and typing |
| [Settings](settings.md) | The settings file, the font and colours, and your own shortcuts |
| [Control from the command line](command-line.md) | Open panes, tabs and windows and move the focus with a command |
| [Layouts](layouts.md) | Save windows, tabs and panes to a file and open them again |
| [Restoring the session](session.md) | Have your windows, tabs and panes back at the next start |
| [Clipboard and selection](clipboard-and-selection.md) | Select, copy, paste |
| [Mouse and scrolling](mouse-and-scrolling.md) | Tab bar, pane headers, dividers, wheel, scrollback, links, text size, programs that use the mouse |
| [Searching](searching.md) | Find text in a pane and its scrollback |
| [Claude Code alerts](claude-code-alerts.md) | See which pane waits for you and go to it, notifications, and the hooks |
| [Dropping files](dropping-files.md) | Drag files onto a pane to copy them, send them through a session or type their paths |
| [The console host](console-host.md) | The optional newer console host: get it, see which one is in use, go back |
| [Troubleshooting](troubleshooting.md) | Messages, log files, known limitations |
