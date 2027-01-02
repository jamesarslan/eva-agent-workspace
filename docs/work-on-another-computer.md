# Work on another computer

**Use it when** the project or the graphics card is on another computer and you want to stay at this one.

You need Eva running on both, and SSH switched on at the other one. Here it is called `gpu-box`:

```sh
eva machines add gpu-box user@192.0.2.10
eva machines pair gpu-box
eva machines agents gpu-box
```

`pair` shows the key of the other computer. Compare it there with the command that Eva names, and say **y**. When your own SSH key does not work there yet, Eva asks once for the password of `gpu-box`. From then on she signs in with a key of her own. `agents` looks for the Eva there.

```text
Done. Eva on this computer (laptop) signs in to gpu-box by herself now.
```

## Give it a job

Tell Eva in your own words. In the terminal with `eva chat --agent eva`, or in a new chat on the page:

```text
Let an agent on gpu-box repair the failing test in demo-repo, and tell me what it changed.
```

She shows what she would send. In the terminal you press **1**, on the page **Allow once**:

```text
? Work on gpu-box

     Start an agent
     Folder: ~/demo-repo
     Message: Find and repair the failing test in demo-repo. …
     Program: Eva Native

  1 or y  Yes, once
```

If Eva does not know the project there, type `eva project add ~/demo-repo` on `gpu-box`, once.

You can go on with something else. The answer comes into the same chat. This one took 33 seconds, with Gemini 4 Neon there:

```text
The agent on gpu-box repaired the failing test in demo-repo and verified
that the test suite passes. …

What it changed
• src/cart.js: Updated total(cart) …

Verification
• Ran npm test (node --test): all 4 tests pass (4 passed, 0 failed).
```

## Look and stop

Ask: "What is running on gpu-box?" or "Stop it." `eva machines agents gpu-box` shows the same without a model:

```text
Eva 0.27.0 on gpu-box
  Nothing needs you.
Working now (1)
  Eva Native  demo-repo, waiting for a message, "Find the failing test in demo-repo, …"
```

On the page the other computer has its own group in the side bar. The **plus** there opens a new chat on that computer, or with **In a project** a job.

## When it goes differently

**A step there needs a yes.** Eva tells you in the chat. Answer on the page of this computer: the question stands on top of the side bar, under **Needs you**.

**Only Chat is available on Windows.** Follow the [Windows Work checks](other-computers.md#windows), then refresh the computer. A current Windows installation with its local Work channel enabled supports remote sessions and Windows PowerShell commands. `eva machines open gpu-box` and then **Open** brings its own Eva into your browser.

**Pairing fails.** Look whether SSH is on at the other computer. [What each message means](machines.md#when-it-does-not-work).

## Next

- [Everything about your other computers](other-computers.md)
- [Answer from your phone](answer-from-your-phone.md)
