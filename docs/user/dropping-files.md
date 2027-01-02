# Dropping files

This page tells you how to drag files onto a pane to copy them into the folder of its shell, to send them through a session to another shell, or to type their paths, and when this is refused.

## The zones

Drag files or folders from File Explorer, or from another program, onto a pane. While the pointer is over it, the pane shows one or two zones:

| Zone | Where | What a drop there does |
|---|---|---|
| **Copy to …** | Left, or on top | [Copies the files](#copying-files) into the folder of the shell. The zone names the folder and, below, shows its full path |
| **Send files here** | Left, or on top, in place of **Copy to …** | [Sends the files](#sending-files-through-a-session) through the session in the pane, such as `ssh`, after asking. Below it says `through ssh; asks first`, with the name of the program |
| **Paste path** | Right, or below | [Types the paths](#what-is-typed) at the shell. Below it says **nothing is run**, or, in a [session you are asked about](#remote-sessions), what it knows of the far shell |

The zone under the pointer is highlighted. Your own files are never moved or deleted.

Terminal 3000 first has to look at what runs in the pane. Until it knows whether it can copy, the first zone says **Copy** and `checking what runs here…`. Once it knows, the zone names the folder, or goes away and **Paste path** takes the whole pane. You can [let go before that](#a-drop-while-it-is-still-checking).

In a WSL pane the distribution is asked. If it fails to answer or takes too long, Terminal 3000 asks again, up to three times while you drag over the pane, so `checking what runs here…` can stay for a while. **Copy to …** or **Send files here** can still appear after that. After the third try the answer stays until you take the files out of the window and drag them in again.

There is no **Copy to …** or **Send files here** zone where a full-screen program is shown, or where the pane is too small for two zones. A drop there types the paths.

The copy zone appears only if it can name the folder. A pane that is too small for that shows only **Paste path**; the reason is `the pane is too small to name the folder`.

A path that is too long for its zone is cut between folders, and `…` marks the cut, as in `D:\first\…\fourth\project-a`. The drive or WSL distribution, the first folder and as many of the last folders as fit stay. If not even one of the last folders fits beside the first one, the first one goes too: `D:\…\project-a`.

On the zone, invisible characters, characters that reorder text and characters that look like `\` or `/` are written as codes of the form `\u{…}`. A folder whose name cannot be seen at all is called **Copy to a folder with an unprintable name**.

A drag with no files in it, such as selected text, is not taken.

## Which pane gets the files

The pane under the pointer. It does not need to have the focus: the drop gives it the focus and brings its window to the front.

A drop counts like a click on the pane. A [name](getting-started.md#names) you are typing for another pane or for a tab is kept, and a [question about closing](getting-started.md#the-question-before-closing) goes away.

The tab bar, pane headers and dividers take no drop.

## When a pane takes no drop

The pointer shows that you cannot drop there when:

- the shell of the pane has ended,
- a question about a paste, about the [far shell](#remote-sessions), about sending, about overwriting or about closing is waiting on the pane,
- you are typing the name of the pane.

A full-screen program gets no copy zone; the reason is `a program is running here`. If it did not ask for bracketed paste, it gets no **Paste path** either. The pane says `a full-screen program would read a pasted path as commands`. A full-screen program here is one that has switched to a separate full screen, as editors and pagers do. With bracketed paste, a program asks to be told that text was pasted, not typed.

While files are being [sent through a pane](#sending-files-through-a-session), or are about to be, both zones stay, under the names **Send files here** and **Paste path**, but they say why nothing is taken: `files are being sent through this pane` or `files are about to be sent through this pane`. Neither is highlighted, and a drop only shows the reason on the bottom row, starting with `nothing was sent:` on the first zone and `nothing was pasted:` on **Paste path**. While a question of the send is on the screen, there are no zones at all.

## Copying files

### When the copy zone appears

The copy zone appears when the shell of the pane is at its prompt and Terminal 3000 knows its folder.

The folder is the one the shell reported last, see [Shell integration](settings.md#shell-integration).

| Pane | What "at its prompt" means |
|---|---|
| PowerShell (Windows PowerShell or PowerShell 7) or Command Prompt | No program that the shell started is still running. A program in its own window, such as an editor you opened from the prompt, counts. So does another shell started inside, such as `cmd` in PowerShell |
| WSL (the pane runs `wsl.exe`) | A shell is in front in every terminal of the pane inside the distribution. Jobs in the background do not count |

There is no copy zone in Git Bash and other `bash`-like shells on Windows, or after you type `wsl` in a Windows shell. To copy into WSL, use a WSL pane, for example with the profile [`wsl:<name>`](settings.md#built-in-profiles).

### Why there is no copy zone

The reason is shown under **Paste path**, or in the middle of the pane if nothing can be dropped.

If the pane is too low or too narrow to show the whole reason, a box beside the pane says `No copying here: <reason>` while you hold the files over it. The box is below the pane, or above it, or over its lower edge, and may cover other panes. If the window is too small for the box, the same sentence is shown on the bottom row of the pane after you drop the files there. If nothing could be pasted either, it follows the other message: `nothing was pasted: a full-screen program would read a pasted path as commands. No copying here: a program is running here`.

| Reason | Meaning |
|---|---|
| `a program is running here` | The shell is not at its prompt, a full-screen program is shown, or the pane runs a program that is not a shell |
| `ssh is running here`, or the name of another program of a [remote session](#remote-sessions) | What you talk to is somewhere else, and [sending](#sending-files-through-a-session) is not offered for it |
| `it cannot be told what runs here` | For example Git Bash, `sudo`, `su`, `tmux` or `screen`, `wsl` typed in a Windows shell, or a WSL pane whose distribution is not known or did not answer |
| `the folder of this shell is not known` | The shell has reported no folder that can be used, for example because shell integration is off or you are in a network folder |
| `the folder is of another WSL distribution` | The shell of a WSL pane reported a folder of another distribution |
| `Windows cannot write into the folder of this shell` | A name in the path cannot be a Windows file name |
| `the folder could not be found inside WSL` | The folder could not be resolved in the distribution |
| `a copy is still running here` | A pane takes one copy at a time |
| `files are being sent through this pane` or `files are about to be sent through this pane` | A pane takes one send at a time |
| `the pane is too narrow to send through` | Sending needs a pane at least 42 columns wide |
| `the pane is too small for both zones` | Files could be sent, but there is no room for the zone. Make the pane larger |
| `the pane is too small to name the folder` | Make the pane larger. A long folder name needs a wider pane |

### The drop

If the zone named a folder when you let go, the files go into that folder. When you let go, Terminal 3000 looks at the pane again. It copies only if the shell is still at its prompt in that same folder. Otherwise nothing is copied, and the bottom row of the pane says why, starting with `nothing was copied:`. If it cannot find this out in time, it copies nothing.

In a WSL pane, links in the path of the folder are followed first, so the zone names the folder where the files really go.

### A drop while it is still checking

If you let go on the zone that says `checking what runs here…`, the drop waits for the answer. Meanwhile the bottom row of the pane says `Checking what runs here before anything is copied`. A drop on **Paste path** does not wait for this.

| What is found | What happens |
|---|---|
| The files can be copied | They are copied into the folder of the shell. The zone had not named it yet; the [result](#the-result) does |
| They can be [sent through the pane](#sending-files-through-a-session) | The drop goes on as one on **Send files here**: nothing is sent before you say yes |
| They cannot | Nothing is copied or typed. The pane says `nothing was copied or pasted: <why>; drop the files again to paste their paths`. The last part is there only if the paths can be typed |
| Nothing within 12 seconds | Nothing is copied or typed. The pane says `nothing was copied or pasted: what runs in this pane was not found out in time; drop the files again` |

`<why>` is usually one of the [reasons for no copy zone](#why-there-is-no-copy-zone).

### Enter waits after a drop

After a drop that may copy or send, on a zone that names a folder, on **Send files here** or on a zone that is still checking, `Enter` does nothing in that pane. This keeps an `Enter` you type ahead from running what stands on the line of the shell. It works again when:

- the question about overwriting is on the screen, where it answers [that question](#files-that-are-already-there),
- the copy goes ahead without a question,
- the question about sending is on the screen, where it answers [that question](#after-the-drop),
- it is decided that nothing is copied,
- or 30 seconds have passed, at the latest.

The same holds for `Enter` with `Shift`, `Ctrl` or `Alt`, unless it is a shortcut of Terminal 3000, for the `Enter` of the numeric keypad, for `Ctrl+M` and `Ctrl+J`, and for typed text with a line end. A paste with a line end is not sent, and the pane says `nothing was pasted: a line end is not sent while dropped files wait`. An `Enter` you keep holding down stays without effect until you let go and press it again.

With [**Type in all panes**](getting-started.md#type-in-all-panes), an `Enter` typed in this pane reaches no pane. One typed in another pane of the tab reaches the other panes, not this one.

### Files that are already there

Before anything is written, Terminal 3000 looks at all you dropped and at the destination. If files would be overwritten, it asks once, on the bottom row of the pane, in one of these forms, depending on the width of the pane:

```
Overwrite 3 of 12 files in project-a? Enter = overwrite, Esc = cancel
Overwrite 3 of 12 files? Enter = overwrite, Esc = cancel
Overwrite 3? Enter = yes, Esc = cancel
Overwrite? Enter/Esc
```

| To | Do this |
|---|---|
| Overwrite them and copy the rest | Press `Enter` alone, once the question has been on the screen for about three quarters of a second |
| Cancel the whole copy, new files included | Press `Esc` |

An `Enter` pressed sooner is ignored: it is not sent to the program, and the question stays. This keeps an `Enter` you were about to type anyway from overwriting files.

**Any other key, or typed text, cancels, also in that first moment.** This includes `Enter` together with `Shift`, `Ctrl`, `Alt` or `Win`. So if you are typing when the question appears, your next key other than a plain `Enter` cancels the copy. The key is not sent to the program.

These do not answer, and the question stays: the shortcuts of Terminal 3000, menu commands, clicks, the mouse wheel and switching to another pane or window. Nothing can be pasted or dropped into the pane while it waits.

### Progress and cancelling

A copy that takes more than a second shows its progress on the bottom row of the pane:

```
Preparing to copy to project-a
Copying 120 of 340 files to project-a
```

To stop it, give the pane the focus and choose **Pane > Cancel copying or sending**. The item is greyed when that pane has no copy and no send. It has no shortcut unless you [give it one](settings.md#command-names) (`transfer.cancel`). `Esc` does not stop a running copy: it goes to the program as usual.

Cancelling does not undo. Files and folders already copied stay. A file that is being overwritten in a folder inside WSL is finished first:

```
Cancelling the copy to project-a
Finishing notes.txt before the copy to project-a is cancelled
```

### The result

When a copy ends, the bottom row says what was done. It goes away when you press a key.

```
Copy to project-a: copied 10, overwritten 2, skipped 1, failed 0
Copy to project-a cancelled: copied 3, overwritten 0, skipped 0, failed 0, not copied 7
Copy to project-a cancelled: nothing was copied
Copy to project-a: copied 2, overwritten 0, skipped 0, failed 1; first: notes.txt: ...
```

The numbers count files. `skipped` counts the links and special files that were left out. After `first:` comes the first thing that failed. Failures are written to [`error.log`](troubleshooting.md#log-files): the first 100 of a copy, then a line with the total.

### Closing during a copy

If you close a pane, a tab or a window while files are being copied for it, Terminal 3000 [asks first](getting-started.md#closing), also while the copy waits for your answer about overwriting. `Enter` closes and cancels the copy. `Esc` keeps what you were closing, and the copy. With [`confirm_close`](settings.md#other-settings) set to `"never"` there is no question: closing cancels the copy at once.

If Terminal 3000 ends while copies run, it cancels them and waits a few seconds for them. What was done is written to `error.log`.

A copy that could not be stopped in time, or a program that was ended by force, can leave files behind. For a copy that did not stop in time, `error.log` has a line that says what may be left. They are:

- in a Windows folder, a temporary file named like `~terminal3000-1234-0.partial`,
- in a folder inside WSL, an incomplete file.

A send through a session is asked about in the same way once it has begun to type: `Close this pane? Files are being sent and would be cancelled.` Closing then cancels it. If Terminal 3000 ends during a send, the far terminal can be left without echo: type `stty sane` and press `Enter` there.

### What is copied

- Files, and folders with everything in them. A folder that is already there is added to.
- Links and junctions, and special files inside WSL such as pipes, are not followed or copied. They count as `skipped`.
- In a Windows folder, a copy keeps the attributes and the time of the last change. A file is copied under a temporary name and then renamed. A read-only file that is there is not overwritten.
- In a folder inside WSL, only the content is copied. A file that is there is written over in place, so a failure midway leaves it incomplete.
- A file that appears at the destination after the check is left as it is.

### When the whole drop is refused

In these cases nothing is copied. The message starts with `nothing was copied:`.

| The message goes on | What happened |
|---|---|
| `the folder "..." cannot be copied into itself` | You dropped a folder onto a shell that is in it or below it |
| `"..." is already in the destination folder` | You dropped something from the folder of the shell itself |
| `"..." has the same name as another item being copied; one would replace the other` | Two dropped items would get one name |
| `"..." is one of the files being copied and would be overwritten` | The copy would overwrite one of its own sources |
| `"..." is a folder, and a file of the same name would be copied there` | |
| `"..." is a file, and a folder of the same name would be copied there` | |
| `"..." is a link or a special file, and nothing is written through it` | It is at the destination |
| `"..." has a name that Windows would read as another name` | Such as a name that ends in a dot |
| `"..." is a whole drive or share; copy the folders or files in it` | |
| `"..." no longer exists` or `"..." could not be read: ...` | A source, or something at the destination, cannot be read |
| `the folder "..." does not exist or cannot be reached from Windows (a Linux symbolic link cannot)` | The destination is gone |
| `there are more than 100000 files and folders` | |
| `"..." is more than 64 folders deep` | |

### Limits of copying

Terminal 3000 judges the prompt by the programs it can see. Check the folder on the zone, and do not drop in these cases:

- A command that PowerShell or Command Prompt runs itself, without starting a program, such as a PowerShell script, is not seen. The shell counts as at its prompt.
- A remote PowerShell session that you enter inside a local pane (`Enter-PSSession`) is not seen. The files are copied into the folder your local shell reported last, on your computer.
- In WSL, a script run as `bash script.sh`, a loop typed at the prompt or a shell started inside another counts as a prompt. The files go into the folder reported last.

## Sending files through a session

When the shell you talk to is on another machine, in a container or belongs to another user, Terminal 3000 cannot copy into its folder. It can send the files through the session itself, by typing them into that shell. No second connection is made and no password is asked for.

### When the zone appears

**Send files here** appears where there is no copy zone and the program in the pane leads to another shell:

| Program | When |
|---|---|
| `ssh` | With a destination, no command, and no option that leaves no shell, such as `-N`, `-f`, `-n`, `-T` or `-W` |
| `docker`, `docker compose`, `podman` | `exec` with `-it` that starts a shell by name, such as `sh` or `bash`. A `run` with `-it` also when it names no command. Not `attach` |
| `kubectl` | `exec` with `-it` that starts a shell by name |
| `gcloud compute ssh` | Without `--command` |
| `wsl` | Typed in a Windows shell, to start the default shell of a distribution |
| `sudo`, `su`, `doas` | Only inside a WSL pane, with a shell started by it, such as `sudo -i` |

It is not offered:

- for `plink`, `mosh`, `mosh-client` or `telnet`, and not for `sudo` of Windows,
- while the program in the pane shows a full screen, uses the mouse or the [kitty keyboard protocol](keyboard.md#kitty-keyboard-protocol), or hides the cursor,
- after you have said that the far shell is PowerShell or `cmd`, see [Remote sessions](#remote-sessions),
- while files are being copied or sent for the pane.

In a WSL pane the zone goes by the name of the program alone. So it can appear for something like `ssh host command` or `sudo apt install`. The drop then says `nothing was sent: what runs here does not lead to a shell`.

### What the far side needs

The shell at the far end has to be of the `sh` kind, such as `bash` or `zsh`, and has to be **at its prompt**. It needs `stty`, `base64`, `mktemp`, `head`, `tr`, and one of `sha256sum`, `shasum` or `openssl`. The folder it is in must be writable.

### After the drop

1. The bottom row says `Checking the files and what runs here`.
2. A question says what would be sent where. It quotes the line of the cursor, up to the cursor, in one of four wordings, depending on the width of the pane and the length of that line:

   ```
   Send 3 files (12 KB) through ssh to the shell at "user@host:~/project-a$"? Enter = send, Esc = cancel
   Send 3 files (12 KB) to "user@host:~/project-a$"? Enter = send, Esc = cancel
   Send 3 files to "user@host:~/project-a$"? Enter/Esc
   Send to "user@host:~/project-a$"? Enter/Esc
   ```

   A long line is cut from the left, and `…` marks the cut. Where even the shortest wording has no room to say where the files go, nothing is asked or sent: `nothing was sent: the pane is too narrow to ask where the files go`.

   **Read the quoted text. It should be the prompt of the far shell.** If it is a password prompt, another program or your local shell, press `Esc`.
3. Press `Enter` alone, once the question has been on the screen for about three quarters of a second. `Esc`, any other key, typed text, a paste with a right click, a shortcut for a tab, a pane or the menu, or switching to another pane, tab or window cancels, and the pane says `nothing was sent`.
4. Terminal 3000 looks at the pane once more, and the bottom row says `Checking the files and what runs here` again. **Leave the pane alone for this moment.** Any key, typed text, paste or drop on the pane cancels the send. A shortcut cancels it too and still does what it says, except that nothing is pasted. The pane says `nothing was sent`, or for a paste, or a drop on **Paste path**, `nothing was pasted: files were about to be sent through this pane, and nothing was sent`. A question about closing that comes up in this moment and is then taken away without closing, for example by a key, a click elsewhere or the window losing the focus, cancels the send too.

   After a send is cancelled in this moment, the pane takes no keys, typed text or paste for one second, so that what you were typing does not reach the program. Shortcuts and menu commands still work, except paste. The message stays until you press a key after that second.

   If the program, the line of the cursor or what the program asks of the terminal has changed, or the pane has just printed something, nothing is sent either: `nothing was sent: the pane changed while the question stood; drop the files again`.
5. It clears the line you are on, with `Ctrl+E` and `Ctrl+U`, and types one line that starts the receiving script. The bottom row says `Asking the far shell what it can do`.
6. The files are sent one after another.

**Anything you had typed on that line is removed.**

Where there is no text left of the cursor, the pane says `nothing was sent: there is no prompt where the cursor is; press Enter in the shell and drop the files again`.

### Much to send

For more than 5 MB in all, a second question comes once the far shell has answered:

```
6.0 MB through the terminal would take about 3 min. Enter = send, C = copy an scp command, Esc = cancel
```

The time is a rough estimate. It depends on where the session seems to lead:

| Session | Estimated speed |
|---|---|
| A container of `docker`, `docker-compose` or `podman` on this computer | About 170 KB a second, with either console host |
| Everything else, such as `ssh`, `kubectl`, `gcloud`, `wsl`, `sudo`, `su` or `doas` | About 30 KB a second with the console host of Windows, about 85 KB a second with [OpenConsole](console-host.md) |

A container counts as being on this computer only if the command line does not point anywhere else. With `docker` and `podman`, any option before `exec`, `run` or `compose` other than `-D`, `--debug`, `-l` and `--log-level` may point elsewhere, such as `-H`, `--context`, `--config` or `--remote`. The options of Compose itself count only when they name a daemon: `-H`, `--host`, `-c`, `--context`, `--connection` or `--url`.

The estimate can be much too short when `ssh` is run from inside the container, or when a far daemon is set by `DOCKER_HOST` or in the Docker configuration, which Terminal 3000 does not see.

| To | Do this |
|---|---|
| Send all the same | Press `Enter` alone |
| Copy a command to the clipboard instead, and send nothing | Press `C`, when the question offers it |
| Send nothing | Press `Esc`, or any other key |

The letter and `Enter` count once the question has been on the screen for about three quarters of a second. Shortcuts, menu commands and clicks leave this question in place. It waits two minutes at most.

After `C` the pane says `nothing was sent; copied to the clipboard:` and the command. If something also went wrong with the send, that follows the command. Paste it into another pane that runs the same kind of shell as this pane's own shell, and run it there.

| Session | Command |
|---|---|
| `ssh` | `scp`. Not from Git Bash and other `bash`-like shells on Windows |
| `docker exec`, `podman exec` | `docker cp` or `podman cp`, one for each file. Not for `run` or `compose` |
| `gcloud compute ssh` | `gcloud compute scp` |

No command is made for `kubectl`, `wsl`, `sudo`, `su` or `doas`, nor where Terminal 3000 cannot make a right one, for example for a folder or host name with a space or a letter such as `é`, or for some options of the session. The question then has no `C`.

**The command goes where the session that Terminal 3000 saw leads.** If you went on from there to another machine, container or user, it points at the wrong one. The same holds if the session was started with an environment variable that leads elsewhere, such as `DOCKER_HOST`. Check the command before you run it.

### Files that are already there

If files of the same names are in the far folder, one [question about overwriting](#files-that-are-already-there) comes before any file is sent. It names the last part of the folder. `Enter` replaces them. `Esc` or any other key cancels the whole send, new files included, as for a copy. The question waits two minutes at most.

A replaced file is a new file: it does not keep the permissions of the old one. If the name is a symbolic link to a file, the link itself is replaced and the file it pointed to stays as it was. If the name is a folder or something else that is not a file, that file fails.

### What is typed into the session

- One line that starts a short script with `sh`. You see it on the screen. It begins with a space, so it stays out of the history of a shell that is set up to ignore such lines. Other shells keep it.
- Then lines that begin with `#`, which the script reads: the names of the files and their contents, encoded as text. They are not shown, because the script turns echo off, and they do not enter the history.

The script writes each file under a temporary name, `.t3k-` and six characters, in the folder of the shell. It checks the contents with SHA-256 and only then gives the file its name. A stored file can be read and written as the `umask` of the far shell allows, and is never executable. The script removes the temporary file when it ends, also when it is interrupted. One can be left if the far shell is killed or the machine goes down. You can delete it.

Inside `tmux` or `screen`, short lines that begin with `@@T3K:` can show on the screen.

If the session ends during a send, Terminal 3000 types nothing more once it notices. A line that reaches your local shell begins with `#`, which PowerShell and `sh` shells take as a comment. Command Prompt says that it does not know the command. In a WSL pane the end of the program is not noticed by itself; the send stops when the far end stops answering.

### While files are being sent

The bottom row shows the progress:

```
Sending 1 of 3 files to project-a: 2.1 of 6.0 MB. Ctrl+C = cancel
```

| What you do | What happens |
|---|---|
| `Ctrl+C` or `Ctrl+Break` in the pane | [Cancels the send](#cancelling-a-send) |
| Other keys and typed text | Nothing. The program receives none of them |
| Paste | Nothing is pasted: `nothing was pasted: files are being sent through this pane` |
| Shortcuts and menu commands, selecting and copying, scrolling back | They work |
| [**Type in all panes**](getting-started.md#type-in-all-panes) | This pane receives nothing, and what you type in it goes to no pane |
| Drop more files on the pane | [Both zones refuse them](#when-a-pane-takes-no-drop). While a question of the send is on the screen, there are no zones |
| Another pane, tab or window | The send goes on |

### Cancelling a send

Press `Ctrl+C` or `Ctrl+Break` in the pane, or choose **Pane > Cancel copying or sending**. The bottom row says `Cancelling the send`. Files already stored stay. The file that was on its way is not stored, unless all of it had been typed already. If you keep `Ctrl+C` held, its repeats do not reach the program, also after the send has ended.

While a question of the send is shown, `Ctrl+C` answers it like any other key: it cancels.

### The result of a send

```
Sent to project-a through ssh: copied 2, overwritten 1, skipped 0, failed 0
Send to project-a cancelled: copied 1, overwritten 0, skipped 0, failed 0, not sent 2
Send to project-a ended: the far end stopped answering; copied 0, overwritten 0, skipped 0, failed 0, not sent 1; "big.bin" may or may not have arrived
nothing was sent: the files are larger than 100 MB in all
```

The numbers count files. `not sent` counts those that are not there because the send ended first. After `first:` comes the first file that failed for a reason of its own.

`may or may not have arrived` names a file that was typed whole and that the far end never confirmed. Look for it in the far folder.

Failures are also written to [`error.log`](troubleshooting.md#log-files). What the messages mean is in [Files that were not sent](troubleshooting.md#files-that-were-not-sent).

### Limits of sending

| Limit | What happens |
|---|---|
| Only plain files | A folder, a link or a special file among them refuses the whole drop |
| At most 100 files | More refuse the whole drop |
| Over 5 MB in all | [A second question](#much-to-send) |
| Over 100 MB in all | Nothing is sent |
| Names | The whole drop is refused for a name longer than 255 bytes, a name with an invisible character or one that reorders text, a name that is not valid Unicode, and two names that are the same or differ only in the case of letters |

1 MB is 1,048,576 bytes here. Spaces, quotes and characters such as `$` or `&` in names are fine.

## What is typed

A drop on **Paste path** types the paths into the pane, quoted for the shell there. Each path is followed by a space. `Enter` is never sent, so nothing runs until you press it. Nothing is copied.

For a file named `notes one.txt` in `C:\work\project-a`, this is what you get:

| Pane | What is typed |
|---|---|
| PowerShell | `'C:\work\project-a\notes one.txt'` |
| Command Prompt | `"C:\work\project-a\notes one.txt"` |
| WSL | `'/mnt/c/work/project-a/notes one.txt'` |

A path is "plain" if it has only the letters `a` to `z` and `A` to `Z`, digits, and `\ / : . _ -`. A space or a letter such as `é` means it is not plain.

| What runs in the pane | Form of each path |
|---|---|
| PowerShell (Windows PowerShell or PowerShell 7) | Plain paths as they are. Others in `'…'`, with each single quote doubled |
| Command Prompt | Plain paths without `/` as they are. Others in `"…"`, with each `%` written as `^%` outside the quotes |
| Git Bash and similar shells on Windows (`bash`, `zsh`, `sh`) | The Windows path in `'…'`. A `'` in it is written as `'\''` |
| A WSL shell | The Linux path, such as `/mnt/c/…`. Plain paths as they are, others as in Git Bash |
| `csh`, `tcsh` | The Windows path in `'…'` |
| A [remote session](#remote-sessions) through `ssh`, `plink`, `mosh`, `mosh-client` or `telnet` | The form of the far shell, which you are asked about |
| Any other remote session, such as `docker` or `kubectl`. `fish`, `xonsh`, `elvish`. Also `sudo`, `su`, `doas`, `sshpass`, `screen` or `tmux` run from PowerShell or Command Prompt | The Windows path in `'…'`, not converted. Names with a quote or `&`, `\|`, `<`, `>` are [refused](#names-that-are-refused) |
| `nu`, or a pane that runs a program that is not a shell | Plain paths as they are. Others in `"…"` |

The form follows the shell, also when a program that you started from it, such as an editor, is in front. If you started one shell from another, the inner one counts. For example, after you type `wsl` in PowerShell, you get Linux paths.

### Remote sessions

A pane counts as a remote session when one of these runs in it: `ssh`, `scp`, `sftp`, `plink`, `mosh`, `mosh-client`, `telnet`, `docker`, `docker-compose`, `podman`, `nerdctl`, `kubectl`, `vagrant`, `az`, `gh`, `gcloud` or `aws`.

A drop on **Paste path** sends no file. It types the path as Windows writes it. To get the file to the other side, use [**Send files here**](#sending-files-through-a-session) where it is offered.

For typing paths, Terminal 3000 cannot find out which shell reads the text at the far end. With `ssh`, `plink`, `mosh`, `mosh-client` and `telnet`, which pass what you type to another machine, it asks you. With the other programs nothing is asked: the path is typed in `'…'`, and a name with any kind of quote, `&`, `|`, `<` or `>` is [refused](#names-that-are-refused).

The first time you drop files on **Paste path** in a session that is asked about, the bottom row of the pane shows a question. In a narrow pane it is shorter. The longest form is:

```
Shell at the far end? L = Linux, P = PowerShell, C = cmd, Esc = cancel
```

| Press | For | What is typed for `C:\work\project-a\it's.txt` |
|---|---|---|
| `L` | `sh`, `bash`, `zsh`, `fish` and other shells of their kind | `'C:\work\project-a\it'\''s.txt'` |
| `P` | PowerShell | `'C:\work\project-a\it''s.txt'` |
| `C` | Command Prompt (`cmd`) | `"C:\work\project-a\it's.txt"` |

`Enter` is never typed.

**Choose the shell that really is there.** The wrong answer gives the wrong quoting, and a file name can then run a command at the far end. If the far shell is none of these, press `Esc` and type the path yourself.

The letter answers alone or with `Shift`, once the question has been on the screen for about three quarters of a second. A letter pressed sooner is ignored: it is not sent to the program, and the question stays.

Every other key, `Enter` and `Esc` included, and typed text cancel the question: nothing is typed, and the key does not reach the remote program. Switching to another pane, tab or window cancels it too, and so does a paste with a right click. A shortcut for a tab, a pane or the menu cancels it and then does what it says.

If the session you were asked about is no longer there when you answer, nothing is typed, and the pane says `nothing was pasted: the session that was asked about is not in front any more; drop the files again`.

#### The answer is remembered

The pane keeps your answer for that one run of the remote program. When the program ends, or the shell of the pane ends, the answer no longer counts, and a new session is asked about again.

While you hold files over the pane, the text under **Paste path** says what will happen, once Terminal 3000 has looked at the pane:

| Text | Meaning |
|---|---|
| `asks which shell is at the far end` | A drop will ask |
| `for a Linux shell at the far end` | You answered `L` |
| `for PowerShell at the far end` | You answered `P` |
| `for cmd at the far end` | You answered `C` |

Terminal 3000 does not see what you do at the far end. If you start another shell there, or go on to a third machine, choose **Pane > Ask again about the far end**, so that the next drop asks again. The item is greyed when the pane remembers no answer. It has no shortcut unless you [give it one](settings.md#command-names) (`drop.forget_shell`).

## Names that are refused

If one path cannot be typed safely, nothing is typed, also not the other paths. The [bottom row](troubleshooting.md#messages-on-the-bottom-row) of the pane says why, starting with `nothing was pasted:`.

| Refused | Where | Why |
|---|---|---|
| Invisible characters and characters that reorder text, including the joiner in some emoji | Every pane | The line would not show what is passed |
| Control characters | Every pane | They would be lost in a paste |
| A name that ends in a dot or a space, or a device name such as `nul` | Every pane. A WSL pane takes it for a file inside its distribution | Windows would read it as another file |
| Any kind of quote, and `&`, `\|`, `<`, `>` | Remote sessions that are not asked about, `csh`, `tcsh`, `fish`, `xonsh`, `elvish`, and `sudo`, `su`, `doas`, `sshpass`, `screen` or `tmux` run from PowerShell or Command Prompt | No quoting is safe without knowing what reads the text |
| `!` | `csh`, `tcsh` | They expand it even inside quotes |
| `"` | Command Prompt, `nu` and other programs | It cannot be quoted there |

In a remote session that is [asked about](#remote-sessions), names with quotes or `&`, `|`, `<`, `>` are typed, in the form you choose. A name that no form can take, such as one with an invisible character, is refused without the question.

Some files inside WSL, seen from Windows, have names with characters that stand for others. Only a WSL pane of the same distribution takes them.

## Files in WSL panes

This is about typed paths.

| You drop | What happens |
|---|---|
| A file on a Windows drive | Typed as `/mnt/<drive>/…`, for example `/mnt/d/…` |
| A file inside the same distribution (`\\wsl.localhost\…`) | Typed as its Linux path, for example `/home/…` |
| A file inside another distribution | Refused |
| A file on a network share | Refused: WSL cannot reach it by this name |

Terminal 3000 knows the distribution if the pane's shell is `wsl.exe` with a distribution named, such as the profile [`wsl:<name>`](settings.md#built-in-profiles). For the default distribution it learns it from [shell integration](settings.md#shell-integration). If it does not know it, files on a Windows drive still work, and files inside WSL are refused. This is also so when you typed `wsl` in a Windows shell.

A Windows shell gets a file inside WSL with its `\\wsl.localhost\…` path.

## Limits of typing paths

| Limit | Most |
|---|---|
| Files in one drop | 10,000 |
| Length of one path | 32,767 characters |
| All paths of a drop together | 4,194,304 characters |
| Text typed | 32 KiB (32,768 bytes) |
| Text typed in Command Prompt | 8,000 characters |
| Length of one path in a WSL pane | 1,024 characters |

When you let go on **Paste path**, Terminal 3000 first looks at what runs in the pane. If it does not find out within 2 seconds, it types nothing. Drop the files again.

## What Terminal 3000 cannot see when it types paths

It decides the form from the programs it can see in the pane.

- A Windows program started inside WSL, such as `cmd.exe` at a bash prompt, is not seen. Nor is a shell or `ssh` started inside WSL. In Git Bash, programs that it starts, such as its own `ssh`, may not be seen. You get the form of the outer shell.
- A remote session started through a script or wrapper, such as a Python wrapper around `ssh`, can be taken for a local one. This includes `az` and `gcloud` when they are installed as `.cmd` files. In Command Prompt, or in a pane that runs such a wrapper in place of a shell, the path is then in `"…"`, and a file name with `$(…)` or backticks could run at the far end when you press `Enter`.
- A background program started after the one you are using can hide it.
- The shell at the far end of a session is known only from your answer. An `ssh` that only makes a tunnel is asked about too. If another of the [remote programs](#remote-sessions), such as `gh`, starts `ssh` for you, nothing is asked.

When you drop files from a source you do not trust, look at the line before you press `Enter`.

Quoting also cannot help in these cases:

- A quote that you left open on the line.
- Command Prompt with delayed expansion on, which expands `!name!`.
- A `.cmd` or `.bat` program run from Windows PowerShell 5.1, which can misread a name with `&`.
