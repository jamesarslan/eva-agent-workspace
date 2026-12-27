# Repair a failing test

**Use it when** a test fails and you want it green. Eva looks for the cause, repairs it and runs your test. If the test still fails, she sees the output and goes on.

In the folder of your project:

```sh
eva run --check "npm test" "Fix the bug that makes the test fail. Leave the test unchanged."
```

Put your own command behind `--check`: `cargo test`, `pytest`, `go test ./...`. It decides when the work is done, not the model.

## What you see

A small shop project, where a coupon also lowered the price of shipping. Shortened, 36 seconds with Gemini 4 Neon, and with `--ask smart` ([below](#when-it-goes-differently)):

```text
× Ran npm test · ended with 1
✓ Read README.md, src/cart.js, src/shipping.js, …
✓ Changed src/cart.js +1 −1
   11 −   return Math.round((goods + shipping) * (100 - percent) / 100)
   11 +   return Math.round(goods * (100 - percent) / 100) + shipping
✓ Ran npm test
…
● Done · 36 s · 22 steps · 1 file +1 −1 · …

Running the check (1 of 3): npm test
The check passed.
```

`git diff` shows the change. To take it back, run `eva -c` in the same folder, type `/undo` and press **y**. That covers the files, not what a command did elsewhere.

## When it goes differently

**The test itself must stay as it is.** The sentence in the task asks for that. To make sure, let the check look too. It then fails as soon as a file that Git knows in `test` was changed:

```sh
eva run --check "git diff --quiet HEAD -- test && npm test" "Fix the bug that makes the test fail. Leave the test unchanged."
```

**"The check still fails."** After three failures Eva stops, prints the output of your test and ends with exit code 6. In our try, one test needed a file that was not on the computer; she repaired the real bug, left that test alone and named the file. More tries: `--check-rounds 6`.

**She stops and asks.** A new Eva asks before commands other than tests, for example `npm start`. **1** says yes, **2** says yes for the whole run. To let her work through, put `--ask smart` behind `eva run`: then she asks only before risky steps. She asks even before a change? Then the [level](safety.md#the-safety-level) is Safe, and `eva level balanced` changes that.

**Eva has no model yet.** [Use a key or a plan](use-a-key-or-a-plan.md).

## Next

- [Every option and exit code of `eva run`](commands.md#eva-run)
- [Turn a bug report into a test first](recipes.md#turn-a-bug-report-into-a-regression-test)
