# Claude Code alerts

This page tells you how Terminal 3000 shows that a Claude Code session in a pane needs you, what ends each alert, and how Claude Code tells the terminal about it.

Claude Code reports through its [hooks](#how-the-reports-get-there): the hooks have to run `t3k.exe hook`. Without them you see no alerts.

## What you see

| State of the pane | On the tab | In the pane header |
|---|---|---|
| The session waits for you | An amber `!` mark and a bold title, blinking | A steady amber `!` mark and a bold label |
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

### Where nothing shows

- With [`tab_bar`](settings.md#other-settings) set to `"auto"` and only one tab, there is no tab bar. If the pane then has no [header](getting-started.md#pane-headers-and-dividers) either, as a single pane without a name, or with `pane_header` set to `"never"`, nothing on the screen shows the alert.
- A tab that is scrolled out of the tab bar shows nothing until you scroll to it. The arrows `‹` and `›` carry no mark.
- A minimized window shows nothing until you restore it.

## What ends an alert

| Alert | It ends when |
|---|---|
| Waiting for a permission or for input | You type or paste into the pane, or the session reports that it went on |
| Waiting for the answer to a question, also one in the text or marked by the wait marker | The session reports that it went on: the question was answered, you sent a new prompt, or the turn ended or was interrupted. Typing alone does not end it |
| Failed | You type or paste into the pane, or the session reports something new |
| Finished, not looked at | You go to the pane, or type into it |

Looking at a pane does not end a waiting or failed alert.

Everything a pane shows is also cleared when:

- the session ends,
- the shell shows a new prompt, which Terminal 3000 knows only with [shell integration](settings.md#shell-integration),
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

## How the reports get there

**The hooks must call `t3k.exe hook`.** Terminal 3000 cannot add them to your Claude Code settings yet. Use the full path of `t3k.exe` if it is not on your `PATH`.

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

In a pane whose program is `wsl.exe`, such as with the [`"wsl"` shell](settings.md#built-in-profiles), Claude Code in WSL can report too. The hooks there run the same Windows `t3k.exe`, by its path as WSL sees it (under `/mnt/`), so WSL must be allowed to start Windows programs. The variables of the pane are passed into WSL, and from there to `t3k.exe`.

This does not work if you start `wsl` yourself in a pane that runs another shell, such as PowerShell: the variables are not passed into WSL then, and `t3k hook` does nothing.

## If no alert appears

- Check that the hooks run `t3k.exe hook`.
- Run Claude Code in a pane of Terminal 3000, and for WSL in a pane that runs `wsl.exe`.
- If a pane shows [`control commands do not work: ...`](troubleshooting.md#control-commands-do-not-work-), reports cannot reach the program either.
- Check [where nothing shows](#where-nothing-shows).
