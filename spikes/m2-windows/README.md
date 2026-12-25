# Spike: windows, menu, hub, foreground

A small program that checks five behaviours of Windows that the design of
tabs, the menu and several windows stands on. A cargo package of its own — not
part of the workspace. Its only dependency is the `windows` crate 0.101.0, as
in `crates/t3k`.

```powershell
cd spikes\m2-windows
cargo build --release
```

## Commands

| Command | Question | Focus |
|---|---|---|
| `m2-windows idle --windows 1\|2 --devices 1\|2 --device hardware\|warp [--menu] [--ms 30000] [--client 640x400] [--out FILE]` | 1 and 5: the cost of idle windows | not taken |
| `m2-windows series [--rounds 3] [--ms 30000] [--out results/idle-series.jsonl]` | all configurations in turn, watching for occlusion (about 14 min) | not taken |
| `m2-windows close --device hardware\|warp [--cycles 10] [--frames 144] [--out FILE]` | 1: two swap chains in one loop, closing the second window | not taken |
| `m2-windows menu-size [--out FILE]` | 5: the size of the client area with a menu bar | not taken |
| `m2-windows interactive [--out results/interactive.jsonl]` | 2, 3, 4 | **taken — run by hand only** |

The measurement windows (`idle`, `series`, `close`) are "always on top", in the
bottom right corner of the primary monitor, shown with `SW_SHOWNOACTIVATE` and
`WS_EX_NOACTIVATE`; they close by themselves.

## Interactive mode (by hand, about 5 minutes)

```powershell
cd spikes\m2-windows
cargo run --release -- interactive
```

Two windows open: the main one with the instructions and a menu bar, and
window B. Do not click the console during the trials. Every key pressed in
these windows goes to the results file — do not type anything private.

**Question 2 — does the hub get messages inside modal loops.** A second thread
posts messages to an `HWND_MESSAGE` window every 10–16 ms or so, and the hub
has a 50 ms timer. The result appears after **leaving** each state (rows with
`"kind":"hub"`).

1. Drag the window frame for 3 s, then the title bar for 3 s.
2. Hold the title bar without moving for 3 s.
3. Click an item of the menu bar, leave it open for 3 s, Esc.
4. Right-click in the window, leave the context menu for 3 s, Esc.

Fields: `state` (`no_modal_loop` is the reference, `nc_call`, `size_or_move`,
`menu_bar`, `popup_menu`), `posted` and `delivered` (sent and received during
the state), `longest_message_gap_ms`, `max_latency_ms`, `timer_ticks`,
`longest_tick_gap_ms`. A difference of 1 between `posted` and `delivered` at
the edge of a state is normal.

**Question 3 — Alt, F10 and the menu.** The keys `1`–`4` choose a variant:

| Variant | What does not reach `DefWindowProc` |
|---|---|
| 1 | nothing (what Windows does by itself) |
| 2 | `WM_SYSCOMMAND(SC_KEYMENU)` after Alt alone or F10 (today's `t3k`) |
| 3 | `WM_(SYS)KEYDOWN/UP` for Alt and F10 |
| 4 | both |

In variants 2–4 `WM_SYSCHAR` (other than space) does not reach
`DefWindowProc` either. In each variant:

1. Press and release Alt alone — does the bar light up? (Esc leaves).
2. F10 (Esc).
3. Alt+F and Alt+X (the menu has `&File`); Alt+Space (Esc).
4. Ctrl+Shift+F10, release everything, wait 2 s — was the menu opened, do the
   arrows and Enter work? (Esc).
5. Release AltGr alone; type AltGr+A.

It records every keyboard message (`"kind":"key"`, with the field
`to_def_window_proc` and the state of Ctrl/Shift/Alt), entering and leaving
the menu loop (`"kind":"menu_loop"`), and after Ctrl+Shift+F10 a row
`open_menu_result` (`menu_loop_entered`, `returned_after_ms`). Whether the bar
looks highlighted has to be noted by hand.

**Question 4 — `SetForegroundWindow` to window B.** F5 (B normal), F6 (B
minimised), F7 (B on another monitor), F8 (press it and click another program
within 5 s), F9 (like F8, with B minimised). In window B, Enter returns to the
main window. After F8/F9 look at the taskbar: does the button flash. It
records (`"kind":"foreground"`): `we_were_foreground`, `returned`,
`target_is_foreground_after`, `flash_window_ex_returned`, and 500 ms later
`foreground_500ms_later`. In F8/F9 `we_were_foreground: true` means that the
switch to another program did not happen and the trial has to be repeated.

To end: Ctrl+Shift+Q or closing the main window (not Esc — that closes a
menu). The last rows are the stretches still open and `summary`. The file is
appended to (`results/interactive.jsonl`).

**This mode has not been run by the author of the spike** — only its pure
parts (counting the stretches, choosing the messages for the variants) are
checked in `cargo test`.

## Results

`results/*.jsonl` — raw JSON rows from the automatic runs.
