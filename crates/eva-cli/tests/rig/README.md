# The rig

A real `eva` in a real pseudo-terminal, a terminal emulator on the other side and a made-up model
server. Each case says which bytes come when and what has to be there afterwards: in the messages
that reached the model, on the screen and in the history, in the modes the terminal is left in, in
the files, in the time it took.

    cargo test -p eva-cli --test rig                                    # what holds today still holds
    cargo test -p eva-cli --test rig every_case -- --ignored --nocapture   # known faults too

| Variable | What it does |
|---|---|
| `EVA_RIG_PROGRAM` | another program in place of the `eva` that was just built |
| `EVA_RIG_CHAT` | how its chat is started; `{server}` is the address of the made-up model |
| `EVA_RIG_ONLY` | parts of names, with commas: `in-paste,screen-table` |
| `EVA_RIG_OUT` | a file for one line of JSON per case, with the reasons |
| `EVA_RIG_JOBS` | how many cases side by side; half the cores, at most 8, if not set |
| `EVA_RIG_CASES` | another file of cases |
| `EVA_RIG_SEE` | a file for the requests and the bytes of the last case, to look at one case alone |

A case that fails is played twice more, because a busy computer can be late. A result that needed
more than one try is marked.

## A case

One line in `cases.jsonl`. `today` says what is wrong today: such a case is left out of the normal
test. **Whoever repairs one deletes its `today`.** `long` cases need much time, a quiet computer or
the right to mount a small disk; they too run in `every_case` only.

- `do`: the steps. A text is typed in one piece, a number is a pause in milliseconds, `{"hex"}` sends
  raw bytes, `{"text","times"}` repeats. `{"until","ms"}` and `{"gone","ms"}` wait for the screen,
  `{"asked":2}` for the second request, `{"idle":true}` for the end of the answer. `{"size":[60,24]}`,
  `{"signal":"HUP"}`, `{"sh":"..."}` (with `$PID`, `$TTY`, `$RIG`, `$EVA_HOME`), `{"end":true}`,
  `{"again":["--continue"]}` starts Eva once more on the same data, with `"beside":true` as a second one.
- `want`: `sent` (what the person said, as the model got it), `left` (what stood in the line: the rig
  sends it and looks), `shows`, `no_shows`, `line` (in one row without a break), `screen`, `raw`,
  `asked_with`, `requests`, `words` (numbered words, each once and in order), `times`, `sh`, `exit`,
  `clean` (modes and keys as before), `called` and `not_called` (stand-in programs).
- `model`: the answers in turn, the last one for all that follow. See `model.rs`.
- `surface`: `chat`, `run` or `home`; `env`, `size`, `before`, `programs`, `reflow`, `wide_dots`, `slow`,
  `answers`: what is special about the place.

## What it keeps away from

Home, data and folder are new for each case. Programs that would reach a clipboard, a window or the
Keychain are replaced by ones that only leave a note. On a Mac `sandbox-exec` closes the network
but for the made-up model, the clipboard and the Keychain. On Linux start it without a network:
`unshare -rn sh -c 'ip link set lo up; cargo test --offline -p eva-cli --test rig'`.

## What it cannot say

It breaks rows as most terminals do (`reflow`), or not at all, and it knows two widths for signs
that are not agreed on. The habits of one terminal, its fonts and its clipboard, tmux and GNU
screen in between, and Windows are outside: they need the real ones.
