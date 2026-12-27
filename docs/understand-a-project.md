# Understand a project

**Use it when** you open a project for the first time, or after a year.

In its folder:

```sh
eva "What does this project do, how do I build it, and where do I start reading?"
```

## What you see

Shortened, 20 seconds with Gemini 4 Neon, in a small shop project:

```text
✓ Read README.md and package.json
✓ Read src/main.js, src/cart.js, src/money.js, src/receipt.js, …

What this project does
demo-repo is a small Node.js ES-module project that calculates shopping cart
totals (in whole cents, formatted in EUR) and formats a text receipt. …

How to build and run it
There is no build step and no external dependencies …
• Run the sample receipt: npm start
• Run the tests: npm test

Where to start reading
1. src/main.js — Entry point showing a sample cart object and calling receipt(cart).
2. src/receipt.js — Orchestrates formatting by combining item lines, shipping, …
…
```

Then ask on in the same window. Good second questions:

- "Follow one order from the click to the database. Name each file."
- "Which three files change most often, and why?"
- "What would break if I removed `src/shipping.js`?"

## Be sure that nothing changes

Put `/plan` in front:

```text
/plan Where would I add a second currency? Name the files.
```

Eva now only reads and may run your tests. The answer is a plan with the files, what can go wrong and how to check it. At the end she asks `Do it like this?`; **n** leaves everything as it is.

## Without any model

`eva look` counts and reads the project by itself, in a moment. Nothing leaves the computer:

```text
Languages: JavaScript (7 files, 69 lines)
Build tools:
  - npm: test `npm test` (stated) [from package.json]
Git: main (clean, 1 commits, no remote)
…
Proposed check:
  npm test
```

## When it goes differently

**The answer stays on the surface.** Name a folder or a question of your own: "Only `src/billing`: who calls it, and what does it assume?"

**You go on tomorrow.** `eva -c` in the same folder opens the same conversation.

## Next

- [Change many files, and look before you keep it](change-many-files.md)
- [Every command and key of a conversation](commands.md#commands-and-keys-of-a-conversation)
