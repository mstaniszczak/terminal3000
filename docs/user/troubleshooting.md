# Troubleshooting

This page explains the messages you may see, where the log files are, and the limitations you may run into.

## When the shell ends

A line appears below the last output:

| Message | Meaning |
|---|---|
| `[process exited with code N]` | The shell ended and returned the code `N`. `0` usually means a normal exit |
| `[process ended]` | The shell ended without a known code |
| `[the pane failed: ...]` | The shell could not be started or the terminal stopped working. The text after the colon says why |

By default the pane stays so that you can read and copy the output. You cannot restart the shell in it. Close the pane with `Ctrl+Shift+W`, or open a new tab with `Ctrl+Shift+T`.

To close panes by themselves, set [`close_on_exit`](settings.md#other-settings) to `"success"`. A pane whose shell ends with exit code 0 then closes, as if you had closed it: the last pane of a tab takes the tab with it, the last tab the window, and closing the last window ends Terminal 3000. The pane still stays, with its usual message:

- after any other exit code,
- after `[process ended]` or `[the pane failed: ...]`,
- if the shell ended less than 3 seconds after it started, so that a shell that ends at once cannot close your window at every start,
- if something still needs the pane when its shell ends: a [question about closing](getting-started.md#the-question-before-closing) it, its tab or its window, a question about a paste or about overwriting files on it, a [name](getting-started.md#names) being typed for it or its tab, or [dropped files](dropping-files.md) being copied for it,
- if a [message on its bottom row](#messages-on-the-bottom-row) is still there when its shell ends, such as an error or the result of a copy, which would otherwise disappear with the pane. A key that you press in the pane before then clears the message.

A pane that stays for one of these reasons does not close later, when the question is answered, the copy is over or the message is cleared.

The setting in force when the shell ends counts. A pane that has already ended stays when you change it.

In bash, `exit` without a number returns the status of the last command. So after a command that failed, `exit` leaves the pane open. `exit 0` closes it.

A wrong value is reported as `close_on_exit: expected "never" or "success"; using "never"`, see [If the file has a mistake](settings.md#if-the-file-has-a-mistake).

## Messages on the bottom row

An error that the terminal can recover from, or the reason a command was refused, is shown on the bottom row of a pane, over the output, on a red background. It goes away when you next press a key.

| Message starts with | What to do |
|---|---|
| `paste failed: the clipboard holds ...` | The clipboard text is over the 16 MiB limit. Paste less, or use a file |
| `paste failed: ... bytes into each of ... panes is more than the limit ...` | A [paste into all panes](clipboard-and-selection.md#pasting-into-all-panes) is too large. Paste less, or turn **Type in all panes** off and paste into one pane at a time |
| `paste failed: the previous paste is still being sent` | Wait for the earlier paste to finish, then paste again |
| `copy failed:` or `paste failed: another program holds the clipboard` | Try again |
| `the paste was cut off` | The program ended before it received all of the text |
| `paste interrupted: ...` | You pressed `Ctrl+C` during a paste, and the rest of it was dropped. See [Stop a large paste](clipboard-and-selection.md#stop-a-large-paste) |
| `clipboard copy ignored: ...` | A program tried to put text on your clipboard from a pane or window you were not in. See [Programs that copy for you](clipboard-and-selection.md#programs-that-copy-for-you) |
| `nothing was pasted: ...` | [Dropped files](dropping-files.md) were not typed. See [Dropped files](#dropped-files) |
| `nothing was copied: ...` | Dropped files were not copied. See [Files that were not copied](#files-that-were-not-copied) |
| `nothing was copied or pasted: ...` | A drop made while the pane was still being looked at. See [Neither copied nor typed](#neither-copied-nor-typed) |
| `Checking what runs here before anything is copied` | Such a drop [is waiting](dropping-files.md#a-drop-while-it-is-still-checking) |
| `Preparing to copy ...`, `Copying ...`, `Cancelling ...`, `Finishing ...` | A copy is running. See [Progress and cancelling](dropping-files.md#progress-and-cancelling) |
| `Copy to ...` | What a copy has done. See [The result](dropping-files.md#the-result) |
| `Checking the files and what runs here`, `Asking the far shell what it can do`, `Sending ...`, `Cancelling the send ...` | Files are being [sent through the session](dropping-files.md#sending-files-through-a-session) |
| `Sent ...`, `Send ... cancelled: ...`, `Send ... ended: ...`, `nothing was sent ...` | What a send has done, or why nothing was sent. See [Files that were not sent](#files-that-were-not-sent) |
| `files cannot be dropped on this window: ...` | [Dropping files](dropping-files.md) does not work in this window. The text after the colon says why |
| `opening a window failed: ...` | No [window](getting-started.md#windows) was opened and nothing changed. The text after the colon says why |
| `the pane is too small ...` or `there is no room ...` | Enlarge the window, or close or resize other panes |
| `pane headers are off (pane_header: never) ...` | A pane is [renamed](getting-started.md#names) in its header. Set [`pane_header`](settings.md#other-settings) to `auto` or `always` and reload the settings |
| `control commands do not work: ...` or `control commands stopped working: ...` | The [commands](command-line.md) cannot reach this Terminal 3000. The text after the colon says why. The rest works as usual. See [control commands do not work](#control-commands-do-not-work-) |
| `the line to run was not typed: ...` | A pane was opened [with `--run`](command-line.md#a-line-to-run), but the line did not reach it. Type it yourself |
| `zsh is not set up to report its folder: ...` | zsh in this pane does not tell the terminal its folder. The text after the colon names the file or variable and the reason. Fix that, then open a new pane. See [zsh in WSL](settings.md#zsh-in-wsl) |
| `cannot open the link to <host>: ...` or `starting the thread that opens the link failed: ...` | A [link](mouse-and-scrolling.md#links) you clicked, or the project address in the [About window](getting-started.md#about-terminal-3000), could not be opened in your browser. The first message names only the host of the address, and the text after the colon says why |
| `a link is still being opened` | Windows has not finished with the link you clicked before. Wait a moment and click again |
| `decoding a picture failed: ...` | The logo in the About window cannot be shown. The window shows the name in its place |
| `... the About window ...`, `reading the message font failed: ...` or `creating a font failed` | The About window could not be opened or placed. The rest of the message says what failed |
| `conpty.dll is beside t3k.exe but OpenConsole.exe is not, ...` or `OpenConsole.exe is beside t3k.exe but conpty.dll is not, ...` | Only one of the two files of the [optional console host](console-host.md) is beside `t3k.exe`, so panes use the console host of Windows. Put both files there, or remove the one that is there, and start Terminal 3000 again |
| `settings.json: ...` | Something in the settings file was not taken. See [If the file has a mistake](settings.md#if-the-file-has-a-mistake) |
| `a copy is kept as session.before...` or `no copy of the session could be kept ...` | A restored pane got the default shell. See [the copy that is kept](session.md#a-copy-before-a-shell-is-replaced) |
| `the session ...` or `the old session.json ...` | Something about the [saved session](session.md). See [its messages](session.md#messages) |
| `the font of the panes cannot be used: ...` | The font of [`font_family`](settings.md#font_family) stopped being usable while Terminal 3000 was running. The default font is used |

### Questions

A question is shown on the bottom row too, on a blue background. It waits for your answer.

`Enter`, or a letter that answers, counts only once you could have seen the question. For closing and for pasting, `Enter` counts as soon as the question is on the screen. For overwriting, for the questions about sending, and for the letters that answer about the far shell or ask for a command, it has to be there for about three quarters of a second. `Enter` with `Shift`, `Ctrl` or `Alt` is not a yes to any question. While the window is minimized, or while files you drag cover the question, it does not count as seen; for overwriting, sending and the far shell the wait then starts again.

| Question starts with | What it asks | More |
|---|---|---|
| `Close this pane?` | Whether to close a pane | [Closing](getting-started.md#the-question-before-closing) |
| `Close tab ...` or `Close the last tab ...` | Whether to close a tab and end the programs in it | [Closing](getting-started.md#the-question-before-closing) |
| `Close the window ...` or `Close window?` | Whether to close the window and end the programs in it | [Closing](getting-started.md#the-question-before-closing) |
| `Exit ...` | Whether to close all windows and end the programs in them | [Closing](getting-started.md#the-question-before-closing) |
| `Send 3 files ...` or `Send to "..."? Enter/Esc` | Whether to send dropped files through the session | [Sending files](dropping-files.md#after-the-drop) |
| `... would take about ...`, `Send 6.0 MB? ...`, `Send? Enter/Esc` or `Send? Enter/C/Esc` | Whether to send more than 5 MB | [Much to send](dropping-files.md#much-to-send) |
| `Close ... Files are being sent ...`, `... cancel send?`, `Close, stop send?` or `Close and end all?` | Whether to close and cancel a send | [Closing](getting-started.md#the-question-before-closing) |
| `Overwrite ...` | Whether dropped files may overwrite files that are there | [Files that are already there](dropping-files.md#files-that-are-already-there) |
| `Close a pane that is not shown ...`, `Close hidden pane?` or `Close hidden, cancel copy?` | Whether to close a pane that is not on the screen | [Closing](getting-started.md#the-question-before-closing) |
| `A copy ... is running ...` or `Close and cancel the copy?` | Whether to close a pane and cancel its copy | [Closing](getting-started.md#the-question-before-closing) |
| `Shell at the far end?`, `Far shell?`, `L = Linux, ...`, `Shell? L/P/C` or `L/P/C?` | Which shell reads the paths of dropped files in a remote session | [Remote sessions](dropping-files.md#remote-sessions) |
| `Paste ...` | Whether to paste text that has a line break | [Clipboard](clipboard-and-selection.md#the-question-before-pasting-several-lines) |

The full wordings of the questions about closing are:

```
Close this pane? Its program is still running. Enter = close, Esc = keep
Close tab 2 "name" and end 3 programs? Enter = close, Esc = keep
Close the last tab "name" and end 3 programs? Enter = close, Esc = keep
Close the window and end 3 programs? Enter = close, Esc = keep
A copy to project-a is running. Close and cancel it? Enter = close, Esc = keep
Close this pane? Its program is still running and a copy to project-a would be cancelled. Enter = close, Esc = keep
Close tab 2 "name", end 3 programs and cancel a copy to project-a? Enter = close, Esc = keep
Close the window, end 3 programs and cancel 2 copies? Enter = close, Esc = keep
Exit and end 3 programs? Enter = close, Esc = keep
Exit and cancel a copy to project-a? Enter = close, Esc = keep
Exit, end 3 programs and cancel a copy to project-a? Enter = close, Esc = keep
Exit and end 3 programs? Files are being sent and would be cancelled. Enter = close, Esc = keep
Close a pane that is not shown? Its program is still running. Enter = close, Esc = keep
Close a pane that is not shown? A copy to project-a is running there and would be cancelled. Enter = close, Esc = keep
```

With a copy and no program, the programs are left out, as in `Close the window and cancel a copy to project-a?`. With nothing left to end or cancel, they ask only `Close this pane?`, `Close tab 2 "name"?`, `Close the window?`, `Exit?` and so on. With one program, they say `1 program`. A long tab name is cut off with `…`. In a narrow pane a shorter wording is used: first the name of the tab or of the folder is left out, then more of the text, for example `Close tab 2? Enter = close, Esc = keep` or `Close? Enter = close, Esc = keep`. The shortest are `Close? Enter/Esc` and `Enter/Esc?`.

## Dropped files

### The copy zone does not appear

Look under **Paste path** for the reason, and see [Why there is no copy zone](dropping-files.md#why-there-is-no-copy-zone). Also:

- While the zone says `checking what runs here…`, Terminal 3000 is still looking at the pane. Wait a moment.
- In a WSL pane whose distribution is slow to answer, hold the files over the pane longer. It is [asked up to three times](dropping-files.md#the-zones). After that, take the files out of the window and drag them in again.
- Make the pane larger. The copy zone appears only if the pane can name the folder.
- If the folder is not known, check [`shell_integration`](settings.md#shell-integration).
- If the reason is `it cannot be told what runs here` and you did not expect that, look in [`error.log`](#log-files) for a line that starts with `pane`, followed by its number. It can say what failed.

### Files that were not copied

These messages start with `nothing was copied: `.

| The message goes on | What to do |
|---|---|
| One of the [reasons for no copy zone](dropping-files.md#why-there-is-no-copy-zone) | See that list. The pane changed, or could not be looked at in time |
| `the folder of this shell is no longer the one that was shown; drop the files again` | Drop the files again |
| `the shell of the pane has ended` or `the shell of the pane does not run` | Use another pane |
| `the files dropped before are still waiting` | Wait a moment, then drop again |
| A path in `"..."` or a count of files | See [When the whole drop is refused](dropping-files.md#when-the-whole-drop-is-refused) |

A drop on the copy zone can also be refused [because of the drag](#because-of-the-drag), for example with too many files.

### Neither copied nor typed

These messages start with `nothing was copied or pasted: `. They follow a [drop made while the pane was still being looked at](dropping-files.md#a-drop-while-it-is-still-checking).

| The message goes on | What to do |
|---|---|
| One of the [reasons for no copy zone](dropping-files.md#why-there-is-no-copy-zone), with `; drop the files again to paste their paths` | Drop the files again to type the paths, or first change what the reason names |
| `what runs in this pane was not found out in time; drop the files again` | Drop the files again |
| `what runs in this pane is not known: looking at it failed; drop the files again` | Drop the files again |
| `the shell of the pane has ended` or `the shell of the pane does not run` | Use another pane |
| `a question was waiting for an answer` or `the name of the pane is being typed` | Finish that, then drop again |
| `the files dropped before are still waiting` | Wait a moment, then drop again |

### Files that were not sent

These messages are about [sending through a session](dropping-files.md#sending-files-through-a-session). Most start with `nothing was sent: `. A message about a send that had begun can also list what was stored before it broke off.

| The message holds | What to do |
|---|---|
| `no answer came; the shell there is not of the sh kind, or was not at its prompt` | Bring a shell of the `sh` kind to its prompt and drop again. One line was typed. If it runs later and typed text does not show, press `Enter` |
| `the far shell has no base64 program`, `the far shell has no program for SHA-256 (...)` or `the far shell lacks a program that is needed (...)` | [Install the program](dropping-files.md#what-the-far-side-needs) there, or copy the files another way |
| `the folder ... cannot be written to` | Change to a folder you can write to, and drop again |
| `the far end could not read what was typed` | Check that the shell was at its prompt, then drop again |
| `the far end stopped answering` or `the far end was interrupted` | Look at the far folder, then drop again |
| `if typed text does not show, type stty sane and press Enter` | The far terminal may have been left without echo. Type `stty sane`, although you do not see it, and press `Enter` |
| `no end was confirmed` | The far script did not say that it ended. Check the files |
| `the session ended` or `the pane was closed` | Start the session again |
| `the question was not answered in time` | A question of the send waits two minutes. Drop again |
| `the send was cancelled` | You cancelled it, or answered a question with no |
| `the pane is too narrow to ask where the files go` | Make the pane wider, then drop again |
| `Windows does not let the terminal watch ... here, so it could not tell when the session ends` | Nothing is sent through that program. Copy the files another way |
| `may or may not have arrived` | Look for the named file in the far folder |
| `what runs here does not lead to a shell` | The program is not one that [sending is offered for](dropping-files.md#when-the-zone-appears), or it no longer runs |
| `there is no prompt where the cursor is` | Press `Enter` in the shell and drop again |
| `the pane changed while the question stood` | Drop again, and do not type until the sending starts |
| `what runs in this pane is not known: looking at it failed` | Drop again. [`error.log`](#log-files) may say what failed |
| `a question was waiting for an answer` | Answer it, then drop again |
| `the shell of the pane has ended` | Use another pane |
| `input of the pane is still being sent` | Wait for a paste to finish, then drop again |
| `files are being sent through this pane` or `files are about to be sent through this pane` | Wait for that send, or cancel it |
| `the files dropped before are still waiting` | Wait a moment, then drop again |
| `there are more than 100 files` or `the files are larger than 100 MB in all` | Send less at a time, or copy the files another way |
| `"..." is a folder; folders are copied only to a local shell` | Drop files only, or pack the folder into one file first |
| `is a link or a special file, and only plain files are sent` | Drop the file itself |
| `the name ... is longer than 255 bytes`, `holds U+..., a character that does not show as it is`, `is not valid Unicode`, `two of the files have the same name apart from the case of letters` or `has the same name as another item being copied` | Rename, or send the files in separate drops |

For one file of a send, after `first:` and in `error.log`:

| The reason | Meaning |
|---|---|
| `it arrived damaged and was removed` | The SHA-256 did not match. Drop it again |
| `it could not be written there` | Also what a full disk gives |
| `something that is not a file has this name there` | A folder, for example |
| `a file of this name appeared meanwhile and was left as it is` | It was not there when Terminal 3000 asked |
| `it changed while it was being sent` | The file on your computer changed |
| `it could not be read: ...` | The file on your computer could not be read |

### A .t3k- file in a far folder

It is the temporary file of a [send](dropping-files.md#what-is-typed-into-the-session). The script removes it when it ends, but it can stay if the far shell was killed or the machine went down. You can delete it.

### Paths that were not typed

The messages in the tables below start with `nothing was pasted: `. Nothing was typed, not even part of the paths.

### Because of the pane

| The message goes on | What to do |
|---|---|
| `a full-screen program would read a pasted path as commands` | Leave the program, or drop on another pane |
| `a question was waiting for an answer` | Answer the question, then drop again |
| `the name of the pane is being typed` | Press `Enter` or `Esc`, then drop again |
| `what runs in this pane was not found out in time` | Drop the files again |
| `the files dropped before are still waiting` | Wait a moment, then drop again |
| `a line end is not sent while dropped files wait` | You pasted text with a line end right after a drop that may copy. [Paste again a moment later](dropping-files.md#enter-waits-after-a-drop) |
| `the session that was asked about is not in front any more; drop the files again` | Drop the files again |
| `files are being sent through this pane` | You pasted or dropped on a pane that is [sending](dropping-files.md#while-files-are-being-sent). Wait, or cancel the send |
| `files are about to be sent through this pane` | You dropped on a pane whose [send](dropping-files.md#after-the-drop) has not started yet. Wait, or cancel the send |
| `files were about to be sent through this pane, and nothing was sent` | A paste or a drop came between your yes and the start of a send. It ended both. Drop the files again |

Other messages about what runs in the pane, or about its shell not running, mean that it could not be looked at. Drop again, or use another pane.

### Because of a name

The message shows the path. Rename the file or folder, or type the path yourself. See [Names that are refused](dropping-files.md#names-that-are-refused).

| The message holds | Meaning |
|---|---|
| `holds U+..., a character that does not show as it is` | An invisible character, or one that reorders text |
| `holds a control character, which would be lost in a paste` | The name has a control character |
| `which could run something at the far end of this session` | A quote or one of `& \| < >`, in a remote session that is [not asked about](dropping-files.md#remote-sessions) |
| `and it cannot be told what reads the text here` | A quote or one of `& \| < >`, where Terminal 3000 cannot tell what reads the text |
| `holds a !, which csh expands even inside quotes` | `!` in `csh` or `tcsh` |
| `Windows would read ... as another file` | A name ends in a dot or a space, or is a device name |
| `is on a network share, which WSL cannot reach by this name` | Copy the file to a drive first |
| `belongs to another WSL distribution, ...` | Drop it on a pane of that distribution |
| `the WSL distribution of this shell is not known` | Use a pane with the profile [`wsl:<name>`](settings.md#built-in-profiles). See [Files in WSL panes](dropping-files.md#files-in-wsl-panes) |
| `the paths are too long to paste` or `too long for cmd.exe` | Drop fewer files |

Rarer messages say that a path is not a full path, is not a file on a drive, is not valid Unicode, holds a double quote, or cannot be written as a WSL path.

### Because of the drag

These messages start with `nothing was pasted: `, or with `nothing was copied: ` if you let go on the copy zone.

| The message goes on | Meaning |
|---|---|
| `the dropped files cannot be read: ...` | The program you dragged from did not hand over a list of files that could be read |
| `the drop holds no file` | The list was empty |
| `too many files dropped at once, at most 10000` | Drop fewer files |
| `a dropped path is too long, ...` or `the dropped paths are too long together, ...` | See [Limits of typing paths](dropping-files.md#limits-of-typing-paths) |

## Commands

These are about the [commands](command-line.md) `split`, `new-tab`, `new-window`, `focus`, `open` and `save-layout`.

### "Terminal 3000 is not running"

The command ends with exit code 3. `split`, `focus`, `save-layout` and `new-tab --window` need a running Terminal 3000, and do not start it. Start it and run the command again. `new-window`, `new-tab` without `--window` and `open` [start it themselves](command-line.md#when-terminal-3000-is-not-running).

You can also see this when you type the command outside Terminal 3000 while the only one running is out of its reach: it [runs as administrator](getting-started.md#starting-it-again), or it is a [second program](command-line.md#more-than-one-running-program) whose first one you closed. Type the command in a pane of that one.

### "Terminal 3000 could not be started: ..."

A command tried to start Terminal 3000 and Windows did not start the program. The text after the colon says why. The command ends with exit code 4. Check that `t3k.exe` is still there and that security software does not block it.

### "Terminal 3000 was started and did not answer"

The command started the program, but the program did not take the command. The command ends with exit code 4. Look at `error.log` (see [Log files](#log-files)). Then start `t3k.exe` without a command: if it cannot start, it shows the reason.

### "Terminal 3000 could not open: ..."

The command started the program, but the program could not open its window. The text after the colon says why. Nothing stays running, and the command ends with exit code 1. For what to do, see [The terminal does not start](#the-terminal-does-not-start).

### "control commands do not work: ..."

This is shown on the bottom row of a pane. This Terminal 3000 runs, but [commands](command-line.md) cannot reach it, and `t3k` started again does not open its windows in it. The text after the colon says why. For example, something else holds the place where commands arrive and cannot be reached or trusted, or `T3K_PIPE` holds a value that cannot be used. The rest works as usual. Close what holds it, or correct `T3K_PIPE`, then restart the terminal.

### "busy"

While a menu is open, or you drag or resize a window by its title bar or border, commands wait. After about 10 seconds the answer is `busy`, and the command is not carried out. Close the menu or let go of the window, then run it again. `t3k` without a command waits while the running program works through the starts before it. If that program makes no progress for about 10 seconds and has not yet taken the start, the start opens its window as a [second program](command-line.md#more-than-one-running-program). The running program then does not open a window for that start as well. If it does not even confirm that it received the start, for example because it is frozen, you get [an error](#the-terminal-does-not-start) and no second program.

A command or a start that Terminal 3000 had already taken when the menu opened or the drag began ends differently. After about 20 seconds it reports `the running program did not answer in time; the command may still be run`: a command ends with exit code 4, and a start opens no second program. When many were waiting, this can happen to several of them. Close the menu or let go of the window. Terminal 3000 then still carries them out, so look for the window or pane before you run the command or start `t3k` again.

### A pane from a command says it failed

If the folder given to `--cwd`, or the `cwd` of a pane in a [layout](layouts.md#folders), cannot be used, the command answers `"ok":true`, but the new pane shows why. A `--run` or `run` line is not run. For example:

```
[the pane failed: cannot start <program>: the folder ... does not exist]
```

`<program>` is the program of the shell. Close the pane with `Ctrl+Shift+W`, fix the problem and run the command again.

| The message ends with | Meaning | What to do |
|---|---|---|
| `the folder ... does not exist` | There is no such folder | Fix the path |
| `the folder ... does not exist or cannot be opened from Windows` | A `\\wsl.localhost` path was not found from Windows | Fix the path |
| `the folder ... does not exist or cannot be reached` | WSL finds nothing there, or a folder on the way cannot be entered | Fix the path, or the permissions |
| `... is not a folder` | The path names a file | Name a folder |
| `the WSL distribution <name> is not available` | The distribution of a `\\wsl.localhost` path does not exist | Fix the name in the path |
| `the folder ... cannot be entered` | The folder is there, but the WSL user of the shell may not enter it | Change the permissions, or name another folder |
| `the folder ... cannot be checked: <reason>` | WSL gave no usable answer about the folder | See the table below |

The messages with `cannot be reached`, `is not a folder`, `cannot be entered` and `cannot be checked` can come from the [check inside WSL](command-line.md#where-the-new-pane-starts). A folder inside WSL can be shown with the name of its distribution, such as `Ubuntu:/home/user/project-a`.

| The reason | What to do |
|---|---|
| A line that `wsl.exe` printed | Read it. Check that the distribution and the user that the shell names exist |
| `wsl.exe ended with code N` or `wsl.exe ended without a code` | Check the distribution and the user that the shell names |
| `wsl.exe did not answer within 30 seconds` | WSL did not answer. Make sure that a WSL shell opens without a folder, then try again |
| `wsl.exe could not be run: ...` | Check the program of the [shell](settings.md#shell) |
| `the output of wsl.exe could not be read` | Try again |
| `` `test` finds nothing in the distribution `` | The distribution cannot answer with its `test` command. Leave out the folder, or use `~` |

### "the layout is not valid: ..."

`t3k open` opened nothing, because the file has a mistake. Each line on the error output names a place in the file and what is wrong there. Fix them and run the command again. See [When something is wrong](layouts.md#when-something-is-wrong) and [The file format](layouts.md#the-file-format).

### "... a comment opened with /* is not closed"

`t3k open` opened nothing. The message names the layout file, and the line and column where the comment opens, with the column counted in bytes:

```
t3k: D:\work\project-a.json: line 2, column 3: a comment opened with /* is not closed
```

Close the comment with `*/` and run the command again.

### "nothing was opened: ..."

The file was read, but it cannot be opened as it is, for example a shell is not installed or the panes do not fit. See the [list of reasons](layouts.md#when-something-is-wrong).

### "... is there already; --force writes over it"

`t3k save-layout` does not replace a file by itself. Choose another name, or add `--force`.

### "... there is no such layout file"

The message shows the path that `t3k open` looked for. A name such as `project-a` means a file in `%APPDATA%\terminal3000\layouts`. A value ending in `.json`, or with `\`, `/` or `:`, is a path. See [Where layouts live](layouts.md#where-layouts-live).

## Starting it again

### I started `t3k` twice and got one program

This is expected. The second start [opens a new window](getting-started.md#starting-it-again) in the running program. A Terminal 3000 started as administrator is separate from a normal one.

## Esc, Ctrl+C or Shift+Enter do nothing in a program

This can happen with [`kitty_keyboard`](settings.md#kitty-keyboard-protocol) set to `true`, see [why it is off by default](keyboard.md#why-it-is-off-by-default). Set it to `false`, choose **File > Reload settings** and open a new pane. A pane that is already open keeps the old setting.

If a program died and left the shell of a PowerShell pane in this state, you can try to turn the protocol off by typing:

```powershell
[Console]::Write("$([char]27)[<99u")
```

If the keys still do nothing, or you cannot type the line, close the pane.

## Boxes in my prompt

An empty box stands for a symbol that no font in use has, often a Nerd Font icon, such as the icon for a file type. Set [`font_family`](settings.md#font_family) to a font of fixed width that has these symbols, such as a Nerd Font, and reload the settings. Or set your prompt to use plain characters instead. The [Powerline separators and symbols](getting-started.md#fonts-and-prompt-symbols), such as the branch symbol, do not need a font.

## The title says "drawing failed, trying again"

Terminal 3000 could not draw and is retrying. The titles of all its windows say so, and return to normal when drawing works again. If it does not, restart the terminal and look at the error log.

## The terminal does not start

If you started it from File Explorer or a shortcut, a message box shows the reason. If you started it from a shell, the reason is printed there, on the error output, and no box appears. The reason is also written to `error.log` (see [Log files](#log-files)). For example, `neither Cascadia Mono nor Consolas is installed` means you need to install one of those fonts.

If a command [started the program](command-line.md#when-terminal-3000-is-not-running) and it cannot open, the command says so. It shows no message box. If such a program fails later, while it is open, it shows the reason in a message box and writes it to `error.log`.

If Terminal 3000 is already running, a new start asks it for a window. If it refuses, the connection is lost, or it does not answer and may still open the window, you see the reason in the same way, for example:

| Message | What to do |
|---|---|
| `the running program closed the connection; the command may have been run` | Look whether the window was opened, then start `t3k` again |
| `the running program did not answer in time; the command may still be run` | The running program may have the start. Close an open menu or let go of a window you drag, then look for the new window before you start `t3k` again. If the program is frozen, end it first |

## Log files

The logs are in `%LOCALAPPDATA%\terminal3000\logs`. Paste that path into the address bar of File Explorer.

| File | Contents |
|---|---|
| `error.log` | Errors the program reported, and a line for each pane that [closed by itself](#when-the-shell-ends) |
| `panic.log` | Short notes about internal crashes |

A file exists only after something has been written to it. Look through a log before you share it: error messages can contain file paths.

## Known limitations

| Limitation | What this means for you |
|---|---|
| Nothing is saved unless you ask | Windows, tabs, names and colours are gone when you end Terminal 3000, unless you turn on [restoring the session](session.md) or [save a layout](layouts.md). Running programs and their output are never kept |
| Few settings for looks | The [font](settings.md#font_family), the [text size](mouse-and-scrolling.md#text-size) and the [colours](settings.md#colors) are the same for all panes. You cannot change the font or the colours of the tab bar, the pane headers or the messages over a pane. There are no ligatures, and no settings for line spacing or the shape of the cursor |
| Sending to another shell has limits | Files only, at most 100 and 100 MB at a time, and slow for much data. It needs a shell of the `sh` kind with a few programs, and is not offered for `plink`, `mosh` or `telnet`. Nothing can be copied back to your computer. See [Sending files through a session](dropping-files.md#sending-files-through-a-session) |
| No bell | A program's bell makes no sound and no visual signal |
| One underline style | Double, curly, dotted and dashed underlines look like a plain underline |
| Extra mouse buttons and sideways scrolling | They are ignored |
| Windows PowerShell 5.1: typed text in the wrong place after a pane gets wider | If the prompt was long enough to wrap in a narrow pane and the pane then gets wider (you drag a divider, a neighbouring pane closes, or the pane moves to a new tab), what you type next is drawn at the wrong place on the prompt line. The command itself is not affected and runs correctly. Press `Enter`, or `Ctrl+L` before typing, to put the line right. The cause is PSReadLine 2.0.0, the line editor that Windows PowerShell 5.1 loads, not the terminal. `cmd` is not affected |
