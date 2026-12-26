# Dropping files

This page tells you how to drag files onto a pane, what is typed there, and when nothing is typed.

## What happens

Drag files or folders from File Explorer, or from another program, onto a pane. While the pointer is over it, the pane shows **Paste path**, and below it **nothing is run**. In a small pane you may see only the first line.

Let go, and the paths are typed into the pane, quoted for the shell there. Each path is followed by a space. `Enter` is never sent, so nothing runs until you press it. Your files are not copied, moved or deleted.

For a file named `notes one.txt` in `C:\work\project-a`, this is what you get:

| Pane | What is typed |
|---|---|
| PowerShell | `'C:\work\project-a\notes one.txt'` |
| Command Prompt | `"C:\work\project-a\notes one.txt"` |
| WSL | `'/mnt/c/work/project-a/notes one.txt'` |

A drag with no files in it, such as selected text, is not taken.

## Which pane gets the paths

The pane under the pointer. It does not need to have the focus: the drop gives it the focus and brings its window to the front.

A drop counts like a click on the pane. A [name](getting-started.md#names) you are typing for another pane or for a tab is kept, and a [question about closing](getting-started.md#the-question-before-closing) goes away.

The tab bar, pane headers and dividers take no drop.

## When a pane takes no drop

The pointer shows that you cannot drop there when:

- the shell of the pane has ended,
- a question about a paste or about closing is waiting on the pane,
- you are typing the name of the pane,
- a full-screen program runs that did not ask for bracketed paste. The pane then shows `a full-screen program would read a pasted path as commands`.

A full-screen program here is one that has switched to a separate full screen, as editors and pagers do. With bracketed paste, a program asks to be told that text was pasted, not typed. A full-screen program that asked for it does get the paths.

## What is typed

A path is "plain" if it has only the letters `a` to `z` and `A` to `Z`, digits, and `\ / : . _ -`. A space or a letter such as `é` means it is not plain.

| What runs in the pane | Form of each path |
|---|---|
| PowerShell | Plain paths as they are. Others in `'…'`, with each single quote doubled |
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

| You drop | What happens |
|---|---|
| A file on a Windows drive | Typed as `/mnt/<drive>/…`, for example `/mnt/d/…` |
| A file inside the same distribution (`\\wsl.localhost\…`) | Typed as its Linux path, for example `/home/…` |
| A file inside another distribution | Refused |
| A file on a network share | Refused: WSL cannot reach it by this name |

Terminal 3000 knows the distribution if the pane's shell is `wsl.exe` with a distribution named, such as the profile [`wsl:<name>`](settings.md#built-in-profiles). For the default distribution it learns it from [shell integration](settings.md#shell-integration). If it does not know it, files on a Windows drive still work, and files inside WSL are refused. This is also so when you typed `wsl` in a Windows shell.

A Windows shell gets a file inside WSL with its `\\wsl.localhost\…` path.

## Limits

| Limit | Most |
|---|---|
| Files in one drop | 10,000 |
| Length of one path | 32,767 characters |
| All paths of a drop together | 4,194,304 characters |
| Text typed | 32 KiB (32,768 bytes) |
| Text typed in Command Prompt | 8,000 characters |
| Length of one path in a WSL pane | 1,024 characters |

When you let go, Terminal 3000 first looks at what runs in the pane. If it does not find out within 2 seconds, it types nothing. Drop the files again.

## What Terminal 3000 cannot see

It decides the form from the programs it can see in the pane.

- A Windows program started inside WSL, such as `cmd.exe` at a bash prompt, is not seen. Nor is a shell or `ssh` started inside WSL. In Git Bash, programs that it starts, such as its own `ssh`, may not be seen. You get the form of the outer shell.
- A remote session started through a script or wrapper, such as a Python wrapper around `ssh`, can be taken for a local one. This includes `az` and `gcloud` when they are installed as `.cmd` files. In Command Prompt, or in a pane that runs such a wrapper in place of a shell, the path is then in `"…"`, and a file name with `$(…)` or backticks could run at the far end when you press `Enter`.
- A background program started after the one you are using can hide it.

When you drop files from a source you do not trust, look at the line before you press `Enter`.

Quoting also cannot help in these cases:

- A quote that you left open on the line.
- Command Prompt with delayed expansion on, which expands `!name!`.
- A `.cmd` or `.bat` program run from Windows PowerShell 5.1, which can misread a name with `&`.

## Copying files into a session

Dropping only types paths. Copying files into the folder of a session is planned.
