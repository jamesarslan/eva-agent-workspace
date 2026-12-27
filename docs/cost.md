# What it costs

Eva is free. What can cost money is the model behind her.

| You use | You pay |
|---|---|
| A model on your own computer | Nothing for each question. The last line says `free` |
| Your ChatGPT plan, or a Claude plan through Claude Code | Your plan, with its own limits. With ChatGPT the last line says `plan` |
| An API key | Your provider, for what is read and written |

## Where you see it

**While you work,** the last line has the cost so far, or what was read and written when Eva does not know the price:

```text
Accept edits · gemini-4-neon · ━───────── 1% · in 33k out 3k · demo-repo main
```

**For the whole chat,** type `/usage`:

```text
This conversation
Read     52k tokens (33k new, 19k reused)
Written  3k tokens
…
Cost: not known for this model
```

That was a small table written and sorted, a file explained and a commit looked up. **Reused** means that the provider had the text already and usually takes less for it.

**What was read and written in the last days:** open `eva home` and type `/usage`, `/usage 30` or `/usage 90`. On the page of the computer where Eva runs it is **Settings**, then **Usage**.

**In a script,** `eva run --output-format json` gives what was read and written under `usage`.

The bill of your provider is the one that counts. Eva's number is an estimate.

## What runs beside your work

- **The judge.** In the [mode Smart](why-she-asks.md#mode-and-level) a small second model can look at unusual commands. `eva judge` shows which one, `eva judge off` ends it.
- **Making a long chat short.** Eva asks the model for a summary when a chat gets full.
- **Your routines,** at their times.
- **Skills she writes herself.** After a correction Eva may keep the lesson. On the page, open **Tools**, **Open skills**, and set **Eva learns by herself** to **Off**.

## Set a limit

For a key, set the limit at your provider. That one holds for every program that uses the key.

In Work you can give a goal a limit in time and, where the price is known, in money: [Persistent](work.md#persistent). One run in a script stops at `--max-steps`.

## Pay less

A small model does small jobs well: Ctrl+X in the terminal changes it between two answers. A new subject deserves a new chat (`/new`), because the old one is read again with each question.

## Next

- [A model on your own graphics card](model-on-your-graphics-card.md)
- [Use a key or a plan](use-a-key-or-a-plan.md)
