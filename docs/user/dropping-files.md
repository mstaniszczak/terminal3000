# Dropping files

This page tells you how to drag files onto a pane to copy them into the folder of its shell or to type their paths, and when this is refused.

## The two zones

Drag files or folders from File Explorer, or from another program, onto a pane. While the pointer is over it, the pane shows one or two zones:

| Zone | Where | What a drop there does |
|---|---|---|
| **Copy to …** | Left, or on top | [Copies the files](#copying-files) into the folder of the shell. The zone names the folder and, below, shows its full path |
| **Paste path** | Right, or below | [Types the paths](#what-is-typed) at the shell. Below it says **nothing is run** |

The zone under the pointer is highlighted. Your own files are never moved or deleted.

The copy zone can appear a moment after **Paste path**, because Terminal 3000 first has to look at what runs in the pane. **Wait until you see it before you let go.** If you let go earlier, the paths are typed.

The copy zone appears only if it can name the folder. A pane that is too small for that shows only **Paste path**, with `the pane is too small to name the folder` below it where there is room.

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
- a question about a paste, about overwriting or about closing is waiting on the pane,
- you are typing the name of the pane.

A full-screen program gets no copy zone; the reason is `a program is running here`. If it did not ask for bracketed paste, it gets no **Paste path** either. The pane says `a full-screen program would read a pasted path as commands`. A full-screen program here is one that has switched to a separate full screen, as editors and pagers do. With bracketed paste, a program asks to be told that text was pasted, not typed.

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

The reason is shown under **Paste path**, or in the middle of the pane if nothing can be dropped. In a low zone it can be left out.

| Reason | Meaning |
|---|---|
| `a program is running here` | The shell is not at its prompt, a full-screen program is shown, or the pane runs a program that is not a shell |
| `ssh is running here`, or the name of another program of a [remote session](#remote-sessions) | What you talk to is somewhere else |
| `it cannot be told what runs here` | For example Git Bash, `sudo`, `su`, `tmux` or `screen`, `wsl` typed in a Windows shell, or a WSL pane whose distribution is not known or did not answer |
| `the folder of this shell is not known` | The shell has reported no folder that can be used, for example because shell integration is off or you are in a network folder |
| `the folder is of another WSL distribution` | The shell of a WSL pane reported a folder of another distribution |
| `Windows cannot write into the folder of this shell` | A name in the path cannot be a Windows file name |
| `the folder could not be found inside WSL` | The folder could not be resolved in the distribution |
| `a copy is still running here` | A pane takes one copy at a time |
| `the pane is too small to name the folder` | Make the pane larger. A long folder name needs a wider pane |

### The drop

The files go into the folder that the zone named. When you let go, Terminal 3000 looks at the pane again. It copies only if the shell is still at its prompt in that same folder. Otherwise nothing is copied, and the bottom row of the pane says why, starting with `nothing was copied:`. If it cannot find this out in time, it copies nothing.

In a WSL pane, links in the path of the folder are followed first, so the zone names the folder where the files really go.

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

To stop it, give the pane the focus and choose **Pane > Cancel copying**. The item is greyed when that pane has no copy. It has no shortcut unless you [give it one](settings.md#command-names) (`transfer.cancel`). `Esc` does not stop a running copy: it goes to the program as usual.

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

If you close the pane, its copy is cancelled. If Terminal 3000 ends, all copies are cancelled, and it waits a few seconds for them. What was done is written to `error.log`. The [question before closing](getting-started.md#the-question-before-closing) is about running programs; it does not mention a copy.

A copy that could not be stopped in time, or a program that was ended by force, can leave files behind. For a copy that did not stop in time, `error.log` has a line that says what may be left. They are:

- in a Windows folder, a temporary file named like `~terminal3000-1234-0.partial`,
- in a folder inside WSL, an incomplete file.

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
| A [remote session](#remote-sessions) | The Windows path in `'…'`, not converted |
| `fish`, `xonsh`, `elvish`. Also `sudo`, `su`, `doas`, `sshpass`, `screen` or `tmux` run from PowerShell or Command Prompt | The same as for a remote session |
| `nu`, or a pane that runs a program that is not a shell | Plain paths as they are. Others in `"…"` |

The form follows the shell, also when a program that you started from it, such as an editor, is in front. If you started one shell from another, the inner one counts. For example, after you type `wsl` in PowerShell, you get Linux paths.

### Remote sessions

A pane counts as a remote session when one of these runs in it: `ssh`, `scp`, `sftp`, `plink`, `mosh`, `mosh-client`, `telnet`, `docker`, `docker-compose`, `podman`, `nerdctl`, `kubectl`, `vagrant`, `az`, `gh`, `gcloud` or `aws`.

The file stays on your computer. The path is typed as Windows writes it, and nothing is sent to the other side.

## Names that are refused

If one path cannot be typed safely, nothing is typed, also not the other paths. The [bottom row](troubleshooting.md#messages-on-the-bottom-row) of the pane says why, starting with `nothing was pasted:`.

| Refused | Where | Why |
|---|---|---|
| Invisible characters and characters that reorder text, including the joiner in some emoji | Every pane | The line would not show what is passed |
| Control characters | Every pane | They would be lost in a paste |
| A name that ends in a dot or a space, or a device name such as `nul` | Every pane. A WSL pane takes it for a file inside its distribution | Windows would read it as another file |
| Any kind of quote, and `&`, `\|`, `<`, `>` | Remote sessions, `csh`, `tcsh` and the rows "the same as for a remote session" | No quoting is safe without knowing what reads the text |
| `!` | `csh`, `tcsh` | They expand it even inside quotes |
| `"` | Command Prompt, `nu` and other programs | It cannot be quoted there |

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

When you drop files from a source you do not trust, look at the line before you press `Enter`.

Quoting also cannot help in these cases:

- A quote that you left open on the line.
- Command Prompt with delayed expansion on, which expands `!name!`.
- A `.cmd` or `.bat` program run from Windows PowerShell 5.1, which can misread a name with `&`.
