# Review before a pull request

**Use it when** your branch is ready and you want a second pair of eyes before other people look.

In the folder of your project, on your branch:

```sh
git diff main... | eva run "Review this change. Name real faults with file and line."
```

Eva gets the change and reads the code around it. She may run your tests.

## What you see

A branch that adds gift wrap to a small shop. The answer, shortened, 56 seconds with Gemini 4 Neon:

```text
1. src/shipping.js:6 — Off-by-one boundary error breaks free shipping at 50.00 EUR
   - Changed goods >= FREE_FROM to goods > FREE_FROM.
   - Fails the existing test test/cart.test.js:9-11: got 5490, expected 5000.

2. src/shipping.js:10 — giftWrapFor ignores item.count
   A gift-wrapped line with count: 2 is charged 350 instead of 700 …

3. src/receipt.js:9-11 — Receipt omits gift wrap while Total includes it
…
What I checked
- Ran npm test: 3 passed, 1 failed. No files were modified.
```

A good answer names a file, a line and an example that goes wrong. When one of them is missing, ask back with `eva -c`.

## In a conversation

Run `eva` and type `/review`. She looks at what you have not committed yet, or at the last commit when there is nothing new. Words behind it set the focus: `/review only the error handling`.

Then write "Repair 1 and 3, and add a test for each". `/diff` shows the result, `/undo` takes it back.

## When it goes differently

**The change is larger than 2 MB.** That is the most a pipe may carry. Take a part: `git diff main... -- src | eva run "…"`.

**You want the review in a file.** Only the answer goes there, the steps stay on the screen:

```sh
git diff main... | eva run "Review this change." > review.md
```

**Your main branch has another name.** Write it instead of `main`, for example `origin/develop...`.

## Next

- [Repair a failing test](repair-a-failing-test.md)
- [Scripts and CI](scripts-and-ci.md)
