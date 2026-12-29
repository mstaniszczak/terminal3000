# Searching

This page shows you how to find text in a pane and in its scrollback.

## Open the search bar

Press `Ctrl+Shift+F`, or choose **Edit > Find**. A search bar opens over the upper right corner of the focused pane. The command is `search`, and you can [give it another shortcut](settings.md#shortcuts). It is not in the right-click menu of a pane.

The bar has a text field, the [result](#the-result), an up button for older matches, a down button for newer ones and a cross that closes it. In a narrow pane it is narrower, and in a very narrow one the result is left out.

If the upper corner would hide the current match, or else the line of the cursor, the bar moves to the lower right corner. There it stays above a message on the bottom row.

Start typing. The search follows the text of the field as you type. It begins at the bottom of what you see and goes upwards; if there is nothing there, it takes the newest match. When you open the bar on the same pane again, your last text is in it, selected, so typing replaces it.

## Keys

While the bar has the keyboard:

| Press | What happens |
|---|---|
| `Enter` or `F3` | Go to the next older match |
| `Shift+Enter` or `Shift+F3` | Go to the next newer match |
| `Esc` | Close the bar |
| `Ctrl+V`, `Ctrl+Shift+V` or `Shift+Insert` | Paste into the field |
| `Ctrl+Shift+F` | Select the text of the field |

After the oldest match comes the newest again, and the other way round. You edit the text with the same keys as when you [type a name](keyboard.md#typing-a-name). **Edit > Paste** pastes into the field too. Line breaks in pasted text are left out.

Nothing you type here reaches the program in the pane, so `Ctrl+C` does not interrupt it while the bar has the keyboard. The other [shortcuts](keyboard.md#shortcuts) of Terminal 3000 still work.

## The keyboard: bar or pane

A click in the pane, moving the focus to another pane, or dropping files on the pane gives the keyboard back to the program. The bar and the highlights stay. To return to the bar, click it or press `Ctrl+Shift+F`.

With the mouse:

| Do this | What happens |
|---|---|
| Click the field or the result | The bar gets the keyboard |
| Click the up or the down button | Go to an older or a newer match |
| Click the cross | The bar closes |
| Right-click or middle-click on the bar | The pane gets the focus, and nothing else happens |

The program in the pane does not receive these clicks, also if it uses the mouse.

The wheel over the bar works as over the text: it scrolls the pane, and with `Ctrl` it changes the [text size](mouse-and-scrolling.md#text-size). The bar itself keeps its size. The pointer is a text pointer over the field and an arrow over the rest of the bar.

A [link](mouse-and-scrolling.md#links) under the bar is not offered. A `Ctrl`+click on a link elsewhere in the pane opens it and, like any click in the pane, gives the keyboard back to the program.

Opening or clicking the bar cancels a waiting question about a paste or about the far end of a session, and the first question about sending files. While another question waits on the pane, such as about overwriting or closing, or files are being sent through it, the bar shows no cursor and takes no keys. It takes them again by itself when that is over.

`Esc` or the cross closes the bar and takes the highlights away. The view stays where it is. When you then type to the program, the view goes back to the newest line.

## The result

| It says | Meaning |
|---|---|
| Nothing | The field is empty |
| `3 of 17` | The current match is the third of 17. Match 1 is the newest, the lowest one |
| `3 of 17+` or `17+ found` | There may be more: the search is still reading, or it stopped at 10,000 matches |
| `17 found` | There are matches, but none of them is the current one |
| `Searching` | Nothing found yet in a long scrollback |
| `No matches` | The text is not there |

All matches in view have a coloured background, and the current one a stronger colour. A link that is also a match keeps these colours and is underlined as a link. The view scrolls only when the current match is out of sight or under the bar, and then shows it in the middle.

## What is searched

- The whole scrollback and the screen. While a [full-screen program](mouse-and-scrolling.md#full-screen-programs) such as an editor or a pager runs, only its screen.
- Plain text. Capital and small letters count as the same, also outside ASCII.
- A match can run over a line that the terminal wrapped onto the next row, but not over a real line break.
- Matches do not overlap.
- Text that a program has hidden is not found.
- A letter with an accent written as one character and the same letter written as a letter followed by the accent count as different text.

## Limits

- The search text has up to 200 characters.
- Up to 10,000 matches are counted. Older ones cannot be reached.
- While new output arrives, the highlights follow it, but the count changes only at your next key or click on a button, or when the pane changes size.
- When the pane [changes size](mouse-and-scrolling.md#when-a-pane-changes-size), also by a change of the text size, the search reads the text again. The same match stays current, also among lines that read the same. The view goes to it only if it was in view before. With more than 10,000 matches, new output that repeats its line can make another of those lines current.
- If its line cannot be found again after such a change, the match nearest the bottom of what you see becomes the current one. The view does not move, and your next `Enter` or `Shift+Enter` goes on from there.
- If the scrollback is cleared, or more output arrives than it holds, the current match may lose its stronger colour. Your next move then goes to the match nearest the bottom of what you see.
