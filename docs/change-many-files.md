# Change many files, and look before you keep it

**Use it when** a change goes through the whole project, and you want to see the plan first and the result before you keep it.

Commit what you have, then run `eva` in the folder of your project and type:

```text
/plan Every cart gets a currency, EUR or SEK, and every price shows it. EUR stays the standard, the shipping numbers stay as they are, any other currency is an error. Add tests.
```

Say what must stay as it is. That saves the most questions.

## What you see

**1. The plan.** Eva reads, may run your tests, and changes no file. After 40 seconds (Gemini 4 Neon, a small shop project):

```text
Plan
1. Currency validation & formatting — src/money.js …
2. Cart validation — src/cart.js …
3. Receipt formatting — src/receipt.js …
4. Tests — test/money.test.js, test/cart.test.js, test/receipt.test.js …
…
What can go wrong
• Falsy values silently defaulting: Using cart.currency || "EUR" would treat …
…
Do it like this?
[y] Yes, do it   [c] Change the plan first   [n] No, only talk on
```

Read the list of files. **c** lets you change the plan in your own words, **y** starts the work.

**2. The change.** Another 34 seconds:

```text
› Do it as planned.
✓ Changed src/money.js +14 −3
✓ Changed src/cart.js +2
✓ Changed src/receipt.js +5 −4
✓ Wrote test/money.test.js +20
…
✓ Ran npm test && npm start && git status --short
● Done · 34 s · 8 steps · 6 files +87 −7
```

A new Eva asks before a command like the last one. **1** lets it run, **2** lets her run such commands for the rest of the chat.

**3. Your look.** `/diff` shows every changed line, `/diff money` only the files with that word in their path. New files stand at the end by name.

**4. Keep it, or not.** Keep it: commit as always. If not, type `/undo`:

```text
  src/money.js +14 -3
  test/money.test.js +20 -0  goes away, it is new
  …
Commands that ran are not undone: npm test && npm start && git status --short
Take Eva's changes to 6 files back?
[y] Yes   [n] No
```

`/redo` brings the change back.

## When it goes differently

**Only one part is wrong.** Say so instead of undoing everything: "Leave `src/cart.js` as it was, check the currency in `src/receipt.js`." The next `/undo` then takes back only this last answer.

**`/diff` says that the folder is not a Git project.** `/diff` needs Git, `/undo` does not.

**A file stays as it is after `/undo`.** Mostly somebody changed it after Eva did. She names it and leaves it alone. [What undo covers](commands.md#commands-and-keys-of-a-conversation), down to the limits, stands with the commands.

## Next

- [Review before a pull request](review-before-a-pull-request.md)
- [Leave a long job running](leave-a-long-job.md)
