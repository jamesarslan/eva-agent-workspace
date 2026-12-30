# Why Eva asks, and how to be asked less

Eva works in your project by herself. She asks before a step that you could not take back, or that changes something outside the project. In the mode **Smart** that means:

| She does it | She asks first |
|---|---|
| Read and search the project | Push, deploy, publish, send |
| Change files in it | Delete a folder that is no build cache, or anything outside the project |
| Run tests, build, and add an ordinary project dependency | Install system software or download and immediately run an unfamiliar program |
| Read pages and search on the web | Read a file with passwords or keys, such as `.env` |

On a new installation, Eva starts in **Smart** at the **Balanced** level. To review commands more often, choose **Accept edits**. Eva can still edit files and run tests in that mode. `/undo` takes back the file changes Eva saved.

## Answer

| Key | What happens |
|---|---|
| 1 or y | Allow this step once |
| 3 or n | Say no |
| 2 or a | Allow repeats of the action shown, such as opening Calculator, in this chat |
| e | Review the choice to allow everything |
| 4 | Give Eva a different instruction |

A number counts at once. A letter takes effect with Enter. The choices depend on the step. Choose **4** to give another instruction, such as “Use the library that is there already.”

**2** covers only the action Eva names. In this example she may open Calculator again in this chat. For an edit, check which folder she names. Another folder needs its own permission. You can change your mind with **Ask again**. If the step needs a new decision every time, as with reading `.env`, Eva leaves out **2**.

## Let Eva repeat a read

When a connected app asks, look at the account and the list of reads on the card. **Allow reads in this chat** covers those reads on that connection. In Work the choice is **Allow reads in this session**. For example, on the built-in Slack connection you can let Eva list channels, read history and open replies while you catch up. Sending a message is a separate decision.

**Allow once** still means once. A changed tool, a different account or a different chat needs its own decision. To end a grant early, open **Review** in Chat or type `/ask` in the terminal. You can also [set a lasting rule for one tool](plugins.md).

## Mode and level

If you see **Extra checks** in the browser, the computer running Eva requires more review for changes and commands. The choice on that computer still applies to its own local chats. For a web search or page, the card says which follow-up steps it can cover.

**The mode** counts for one conversation. The last line shows it, and Shift+Tab goes to the next, from the first to the last and round again:

1. **Ask for everything:** asks before each change, command and web page.
2. **Ask for changes:** reads, looks on the web and tests alone, asks before the rest.
3. **Accept edits:** changes files and tests alone, asks before other commands.
4. **Smart:** works alone in the project and asks before risky steps.

Choose `/mode smart` for routine project work. In Smart, a second model can check unusual commands against your request. Type `eva judge` to see which model is available. If a judge cannot answer a question sent to it, Eva asks you.

**The level** counts for the whole computer. At **Safe** Eva stays with Ask for everything. `eva level` shows it, `eva level balanced` lets her work.

## Choose a mode at startup

In a project, start with `eva` for routine edits and tests. To choose a different mode, add `--ask` to `eva`, `eva -p` or `eva run`. The choice overrides saved full access and the chat’s usual mode for this start. To remember a mode for the chat, choose it with `/permissions`.

```sh
eva --ask edits                           # edit and test, ask before other commands
eva --ask changes                         # ask before editing
eva -p --ask everything "Read the code"   # refuse any step that needs approval without a terminal
```

At Safe, only `--ask everything` is available. You can also choose `--ask smart` at Balanced or Turbo. If you also pass `--allow files`, it overrides `--ask` for file edits. At Turbo, `--allow all` overrides it for commands too. A model preset changes the models without granting permissions.

## No questions at all

```sh
eva --yolo
```

This gives Eva full access to commands, folders and the network until you quit or type `/ask`, including when you switch chats or folders. Use `eva run --yolo "TASK"` for a single task. Choose either `--ask` or `--yolo` at startup.

The first time, Eva asks you to confirm. She still refuses to wipe the disk or your home folder, and to change herself. Use `/mode full here` to save this choice in one folder and `/mode full never` to remove it. Only use full access where you can afford to lose the files.

Local full access does not carry over to agents or routines. In [Work](commands.md#eva-work-and-eva-preset), `eva work start demo-repo --yolo --once` requests Turbo for one session. It needs Turbo on that computer. Without `--once` it can save that choice for the project. The other agent's own approval checks still apply.

## One app that asks too often

Choose **Always allow this tool** on its card, or set it to **Allow** [on the page of the app](connect-an-app.md#what-it-may-do). For what deletes, sends or pays, **Always allow this tool** is not offered on the card; change it on the page of the app instead.

## “Do you trust this folder?”

Some projects bring programs that start by themselves, for example through a Git setting or a hook. Eva names them and asks. For a project of your own, say **Yes, they may run**. With **Work without them** the rest goes on, and Eva asks before a Git command that could start one. **Not now** leaves the question for next time. When one of the programs changes, she asks again.

## Next

- [Everything about safety](safety.md)
- [What leaves your computer](privacy-and-security.md)
