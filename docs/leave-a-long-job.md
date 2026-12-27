# Leave a long job running

**Use it when** the work takes longer than you want to sit there. A chat in a folder ends with its window. A Work session goes on.

Eva must run in the background. `eva setup` arranges that. On Linux and Windows, `eva service start` then starts her now. Then, once for each project:

```sh
eva project add ~/demo-repo
```

And the job:

```sh
eva work start demo-repo --harness eva --attach "Write a test for every function in src that has none yet, one file after the other. Run npm test after each file. Repair the faults you find in src."
```

## What you see

Eva makes a plan and works through it. Shortened, with Gemini 4 Neon:

```text
Started work session ws_b0f20af908 (eva, …)

✓ Wrote test/money.test.js +9
Plan 1 of 4 done
  ✓ Inspect existing tests and src files
  ● Add test for formatPrice in src/money.js and run npm test
  ○ Add test for shippingFor in src/shipping.js and run npm test
  ○ Repair coupon fault in src/cart.js and run npm test
```

**Write on while she works.** Your message waits and comes next: "Also test a cart without items." With `/btw Which file are you in?` you get an answer beside the work, which goes on.

**Leave with Ctrl+B** (in tmux press it twice), or close the terminal. We did, and two minutes later the job was done:

```text
$ eva work
Needs you: nothing waiting.
Sessions:
  ws_b0f20af908  idle  demo-repo  …  "Write a test for every function in src …"
```

**Come back** with `eva work attach ws_b0f20af908`, and `/diff` shows what changed, `/undo` takes the last answer's changes back. On the page, open it from the list in the side bar: **See change** and **Undo** stand under the answer.

## When it goes differently

**She waits for you.** `eva work` says so and gives the line that answers:

```text
Needs you (1):
  [approval] ws_b0f20af908  [demo-repo]  Install prettier?
    -> eva work allow ws_b0f20af908 …  |  eva work deny ws_b0f20af908 …
```

You can also [answer from your phone](answer-from-your-phone.md).

**She stops before the goal.** Attach and type `/goal`, with a goal that can be checked: `/goal Every function in src has a test, and npm test passes.` Eva then works on, answer after answer, until the goal is checked and reached, for four hours at most.

**The computer sleeps.** Then the work sleeps too. For nights, use one that stays on: [Work on another computer](work-on-another-computer.md).

## Next

- [Work sessions in full](work.md)
- [A routine each morning](a-routine-each-morning.md)
