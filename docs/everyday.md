# In the terminal

`eva` in a folder, and you talk. `/quit` or Ctrl+D leaves, and `eva -c` goes on where you stopped. These make the rest of the day easier.

## Stop, undo and other keys

| Type | And |
|---|---|
| a message while Eva works | It waits and comes next. With Enter on the empty line it goes in now |
| `Esc` | Stops Eva. Your draft stays |
| `/btw Which port was it?` | An answer beside the work, which goes on |
| `@src/sh` and Tab | Names a file. A few letters are enough |
| `!git log --oneline` | Runs the command yourself. Eva sees the output with your next message |
| `/plan` and the task | A plan first. Nothing changes until you say yes |
| `/diff` | What changed |
| `/undo` | Undoes what Eva changed last in your files. `/redo` brings them back |
| `/rewind` | Goes back to before an earlier message, as a new chat |
| Ctrl+X | Another model, from the next message |
| `/compact` | Sums up the older part of a long chat. The whole chat stays saved |
| `?` on the empty line | All keys |

## Resume a chat, also from yesterday

```sh
eva -c              # go on with the last chat of this folder
eva -r              # choose an earlier one
eva -r coupon       # … with this word in its name
eva "Run the tests" # start with this message
```

## The last line

```text
Accept edits · gemini-4-neon · ━───────── 1% · in 33k out 3k · demo-repo main
```

How much Eva may do alone (Shift+Tab changes it), the model, how full the chat is, what was read and written, and where you are.

After work a line says what happened:

```text
● Done · 24 s · 10 steps · 1 file +1 −1 · tests passed
```

**Tests passed** stands there only when Eva saw the tests pass after the last change.

## Next

- [Every command and key](commands.md#commands-and-keys-of-a-conversation)
- [Rules, commands and skills of your project](project-rules.md)
