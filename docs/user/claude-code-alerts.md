# Claude Code alerts

This page tells you how Terminal 3000 shows that a pane needs you, how to get to it, what ends each alert, and how Claude Code and other programs tell the terminal about it.

Claude Code reports through its hooks: they have to run `t3k.exe hook`. Without them you see no alerts for Claude Code. [One command adds them](#installing-the-hooks). Programs without hooks can ask for you with a [notification](#notifications-of-other-programs).

## What you see

| State of the pane | On the tab | In the pane header |
|---|---|---|
| The pane waits for you | An amber `!` mark and a bold title, blinking | A steady amber `!` mark and a bold label |
| The turn ended in an error | A red `!` mark and a bold title, blinking | A steady red `!` mark and a bold label |
| The turn ended and you have not looked yet | A small green dot | A small green dot |
| Working, or nothing to report | No alert mark | No alert mark |

A blinking tab changes between two looks every 600 ms. In the first the `!` is in a filled box and the title is coloured. In the second the `!` stands alone and the title has its usual colour. The title is bold in both. On a tab that has a [colour](getting-started.md#colours) of its own, the title keeps its usual colour and only the mark changes. You can [stop the blinking](settings.md#alerts).

An alert mark takes the place of the dot that says a pane [has printed something](getting-started.md#the-tab-bar).

### The pane you are in

The pane you are in is the focused pane of the window that is active. It shows its mark like any other, but it does not make its tab blink. When you switch to another window or program, it does.

### Tabs with several panes

A tab sums up its panes. A waiting pane comes first, then a failed one, then a finished one.

While a pane other than the one you are in waits or has failed, the tab blinks and shows what those other panes say. So if the pane you are in waits and another pane of the tab has failed, the tab is red.

### The taskbar button

When a pane starts to wait or fails in a window that is not in front, the button of that window on the Windows taskbar flashes. The window does not take the keyboard from you. The button flashes until you go to the window, or until no pane in it waits or has failed. A finished turn does not make it flash. If you have been to the window, a pane that was waiting already does not start the flashing again, unless it then fails.

You can [turn this off](settings.md#alerts).

### Where nothing shows

- With [`tab_bar`](settings.md#other-settings) set to `"auto"` and only one tab, there is no tab bar. If the pane then has no [header](getting-started.md#pane-headers-and-dividers) either, as a single pane without a name, or with `pane_header` set to `"never"`, nothing in the window shows the alert.
- A tab that is scrolled out of the tab bar shows no mark until you scroll to it. The arrow on its side, `‹` or `›`, turns amber if a tab beyond it waits for you, and red if one has failed and none waits. A finished turn does not colour an arrow. A very narrow window has no arrows.
- A minimized window shows nothing until you restore it. Its [taskbar button](#the-taskbar-button) still flashes.

## Going to the pane that waits

### When you switch tabs

When you bring another tab to the front, the focus goes to the pane of that tab that has waited longest. A failed pane counts like a waiting one. A finished turn does not count. If no pane of the tab waits or has failed, the tab keeps the pane you focused there last. If another pane of the tab is zoomed, the zoom ends.

This happens when you:

- click a tab,
- use **Next tab**, **Previous tab** or a shortcut or menu item that goes to a tab by its number,
- rename a tab that is not shown,
- close the tab in front, or the last pane in it,
- move a pane into another window, and so bring another tab to the front in the window it left.

It does not happen when you [jump to a pane](getting-started.md#pane-headers-and-dividers), go to a tab with [`t3k focus`](command-line.md#focus), open a [layout](layouts.md) or go to a window. An alert that arrives never moves the focus. Nor does it happen when a tab comes to the front because a pane closed by itself after its program ended.

### Next waiting pane

Press `Ctrl+Shift+J`, or choose **Pane > Next waiting pane**. It takes you to a pane that waits or has failed, in any tab of any window. The panes are taken in the order of how long they have waited, the longest first. Press again for the next one. After the last comes the first. If the pane you are in does not wait, you go to the one that has waited longest.

The tab of the pane is shown, and a zoom of another pane in it ends. A pane in another window brings that window to the front. If no pane waits or has failed, nothing happens.

The alert of a [notification](#notifications-of-other-programs) ends as soon as you reach its pane. The next press then starts again from the pane that has waited longest.

### Dismiss alert

**Pane > Dismiss alert** ends the alert of the focused pane: waiting, failed or finished. Use it when nothing else is going to end it, for example after Claude Code was killed. It changes nothing in the program, and later reports show again. It has no shortcut unless you [give it one](settings.md#command-names).

## What ends an alert

| Alert | It ends when |
|---|---|
| Waiting for a permission or for input | You type or paste into the pane, or the session reports that it went on |
| Waiting for the answer to a question, also one in the text or marked by the wait marker | The session reports that it went on: the question was answered, you sent a new prompt, or the turn ended or was interrupted. Typing alone does not end it |
| Failed | You type or paste into the pane, or the session reports something new |
| Finished, not looked at | You go to the pane, or type into it |
| Waiting after a [notification](#notifications-of-other-programs) | You go to the pane, or type or paste into it |

You can also [dismiss](#dismiss-alert) any alert.

Looking at a pane does not end a waiting or failed alert of Claude Code. It does end the alert of a notification.

Everything a pane shows is also cleared when:

- the session ends,
- the shell shows a new prompt, which Terminal 3000 knows only with [shell integration](settings.md#shell-integration). The alert of a notification stays,
- the program of the pane ends,
- you close the pane.

So if Claude Code is killed in a shell without shell integration, its alert stays until one of the other things happens.

A pane keeps its alert when you move it to another tab or window.

## Hook events

This is what Terminal 3000 does with the input of a hook, by its `hook_event_name`. Other events and other notifications are ignored.

| Event | What the pane does |
|---|---|
| `UserPromptSubmit` | Working |
| `PreToolUse` for the `AskUserQuestion` tool | Waits: a question |
| `PostToolUse` for the `AskUserQuestion` tool | Working |
| `PermissionRequest` | Waits: a permission. For `AskUserQuestion` it counts as a question |
| `Notification` of type `permission_prompt` or `agent_needs_input` | Waits, if the pane does not wait or show an error already |
| `Stop` | Depends on [how the turn ended](#how-the-end-of-a-turn-is-read) |
| `StopFailure` | Failed |
| `Interrupt` | The alert ends |
| `SessionEnd` | The alert ends |

An input with an `agent_id` comes from a task that the session handed on. Only its questions, permission requests and notifications count. A permission it asks for stays when the session's own turn ends, and it does not replace a question of the session.

## How the end of a turn is read

The last message of the turn is checked in this order:

1. **The wait marker.** The last non-empty line is the marker, `[CZEKAM]` unless you [change it](settings.md#alerts). The pane waits.
2. **A question in the last paragraph.** The pane waits.
3. **Background tasks** are still running. No alert: the work goes on.
4. Otherwise the turn is finished.

The marker is the reliable way. To use it, tell Claude Code to end an answer with that line when it waits for you, for example in the instructions you give it. Recognising a question is a guess from the text.

A question is found like this:

- A `?` counts when it ends a sentence, also before closing quotes, brackets or other punctuation. A full-width `？` counts anywhere.
- Code blocks, inline code and URLs are not read as questions. Neither are `??`, `?.` and `a ? b : c` written as code operators.
- If the message ends in a list or a table, such as lettered options, the question before it counts too.
- A heading counts only as the last line of the message.

A marker inside a code block or a quote does not count.

## Notifications of other programs

A program that has no hooks can ask for you too, such as one that runs on another computer. It prints one of two escape sequences, and the pane then waits for you, with the amber mark:

| Sequence | What the program prints |
|---|---|
| `OSC 9` | `ESC ] 9 ; text`, ended by `BEL` or `ESC \` |
| `OSC 777` | `ESC ] 777 ; notify ; title ; text`, ended in the same way |

Terminal 3000 does not show the title or the text.

To try it, run this in bash or zsh, and switch to another tab within five seconds:

```sh
sleep 5; printf '\033]9;done\a'
```

- A pane you are in shows nothing: you are looking at it already.
- A new prompt does not end the alert, so you can print the notification right after a long command.
- In a pane that already waits, has failed or shows a finished turn, a notification changes nothing.
- Once a report of a Claude Code hook has reached a pane, notifications in that pane are ignored. This lasts until the session ends, the shell shows a new prompt or the program of the pane ends.
- An `OSC 9` with no text does not count. Nor does one whose text is a number, or starts with a number and `;`. Programs use these for other things, such as `9;4` for progress.
- Of `OSC 777`, only `notify` counts.
- A sequence longer than 4 KiB is ignored.

## Installing the hooks

`t3k hooks install` adds the hooks to the settings file of Claude Code. Do it in two steps. First look at the change:

```powershell
t3k hooks install
```

This shows the lines that would be removed (`-`) and added (`+`), and writes nothing. Then make the change:

```powershell
t3k hooks install --apply
```

For Claude Code in WSL, name the distribution:

```powershell
t3k hooks install --wsl Ubuntu
t3k hooks install --wsl Ubuntu --apply
```

Without `--wsl`, the command works on the settings of Claude Code on Windows. Terminal 3000 does not need to be running. For the options and the places of the settings files, see [`t3k hooks`](command-line.md#hooks).

### What is added

There is one entry for each event, and each runs the `t3k.exe` you ran the command with. The events are those of [the table above](#hook-events), with `PreToolUse` and `PostToolUse` for `AskUserQuestion` only, and `Notification` for `permission_prompt|agent_needs_input`. This is how the entry for `Stop` looks in a file that had no hooks. The other events are written beside it:

```json
{
  "hooks": {
    "Stop": [
      {
        "hooks": [
          {
            "type": "command",
            "command": "C:\\Tools\\t3k.exe",
            "args": [
              "hook"
            ],
            "timeout": 5,
            "async": true
          }
        ]
      }
    ]
  }
}
```

For WSL, `command` is the path of `t3k.exe` as the distribution sees it, such as `/mnt/c/Tools/t3k.exe`.

Your other hooks and settings stay as they are written.

An entry counts as one of Terminal 3000 if its `type` is `command`, its `args` list holds `"hook"` and nothing else, and its `command` is a path to a file named `t3k.exe`. `install` puts all such entries into the form above, so changes you made to them are lost. An entry in another form, for example with `hook` inside `command`, is left alone, and `install` adds its own beside it. Remove such an entry yourself.

If you move `t3k.exe`, run `install --apply` again from its new place.

If Windows and WSL use the same settings file, it can hold the path for one of them only: the one you installed last.

### The backup

Before the file is changed, it is kept beside it under a name such as `settings.json.t3k-20260131T235959Z.bak`, with the time in UTC. The command prints the path. On Windows the backup is the old file itself under the new name, so it keeps its access rights and attributes. Terminal 3000 does not delete old backups. A file that did not exist gets no backup.

If the file changes while the command works on it, nothing is written, and you are asked to run the command again. On Windows, if another program writes at the very last moment, a warning says that its change is in the backup.

If Windows fails in the middle of replacing the file and the old file cannot be put back, the message ends with `what was there is in ...` and names the backup.

### Before you run it

- **The output can show secrets.** It prints the changed lines and a few lines around them, also with `--apply`. Look before you share it. Of a long line it shows only a part of up to 200 characters. If a changed line is cut, it says `A long line is shown in part: more of it changes than is shown.`
- With `--wsl` and without `--file`, the command asks your login shell in the distribution where the file is. So the start-up files of that shell run, also when you only look at the change.
- If the file has `"disableAllHooks": true`, the command warns you: `hooks are switched off in this file`. It does not change that setting.

### When a file is refused

Some files are not edited. The command says why, and leaves the file as it was:

- a file that is not plain JSON, for example with comments or trailing commas,
- an empty file,
- a key written twice in one object,
- a file that is not UTF-8, for example UTF-16,
- a file larger than 4 MiB, or one that would become larger with the hooks,
- `hooks` in a form that Claude Code does not have, for example a list where an object belongs,
- with `--apply`, a file that is read-only.

### Removing the hooks

```powershell
t3k hooks uninstall
t3k hooks uninstall --apply
```

This works like `install`, with `--wsl` for WSL, and removes the entries of Terminal 3000, those of every copy of the program. Lists that are left empty by this are removed too. To remove only the hooks that run the `t3k.exe` you start, add [`--this-program`](command-line.md#hooks).

## How the reports get there

The hooks call `t3k.exe hook`. [`t3k hooks install`](#installing-the-hooks) sets that up. If you write a hook yourself, give the full path of `t3k.exe` if it is not on your `PATH`.

[`t3k hook`](command-line.md#hook) reads the input of the hook on standard input and passes it to the running Terminal 3000. It knows its pane from the [variables of the pane](settings.md#variables-in-every-pane). So that it never gets in the way of Claude Code:

- it prints nothing and always ends with exit code 0,
- it does nothing when it is not run in a pane of Terminal 3000,
- it never starts Terminal 3000,
- it takes 5 seconds at most.

A report that cannot be delivered is lost without a message, for example when Terminal 3000 is too busy to answer in about a second.

Terminal 3000 ignores a report:

- for a pane that is closed or whose program has ended,
- from a pane of another run of Terminal 3000,
- that is older than the last one it applied to the pane. Reports can overtake each other,
- that is larger than 8 MiB, which a hook for a very large file can be.

Only the last 16 KiB of the last message are read.

## WSL

Claude Code in WSL can report too: in a pane whose program is `wsl.exe`, such as with the [`"wsl"` shell](settings.md#built-in-profiles), and after you type `wsl` in a pane of another shell, such as PowerShell or Command Prompt. The hooks there run the same Windows `t3k.exe`, by its path as WSL sees it, so WSL must be allowed to start Windows programs. [Install them with `--wsl`](#installing-the-hooks). The variables of the pane are passed into WSL, and from there to `t3k.exe`.

A `wsl` that you start yourself gets no [shell integration](settings.md#shell-integration), so a new prompt inside WSL does not clear an alert there. If Claude Code is killed, its alert stays until you leave WSL and the Windows shell, if it has shell integration, shows a new prompt, until you [dismiss](#dismiss-alert) it, or until one of the other things in [What ends an alert](#what-ends-an-alert) happens.

## If no alert appears

- Run `t3k hooks install`, with `--wsl` for WSL, without `--apply`. If it says `Nothing to change in ...: the hooks are there already.`, they are installed. If it shows changes, run it again with `--apply`.
- Look for the [warning that hooks are switched off](#before-you-run-it) in the output of that command.
- Run Claude Code in a pane of Terminal 3000, on Windows or in WSL. For WSL, [install the hooks with `--wsl`](#installing-the-hooks).
- If a pane shows [`control commands do not work: ...`](troubleshooting.md#control-commands-do-not-work-), reports cannot reach the program either.
- Check [where nothing shows](#where-nothing-shows).
