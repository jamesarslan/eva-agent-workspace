# Coming from another agent

**Use it when** you know Claude Code, Codex, OMP, Pi, Goose or Gemini CLI. Much of what you have works at once.

```sh
cd ~/demo-repo
eva
```

Eva reads the `AGENTS.md` of the project, or `CLAUDE.md` when there is none. She also takes the project's own commands in `.claude/commands` and its skills in `.claude/skills` and `.agents/skills`.

## Take a chat along

```sh
eva history
eva history carry 7b0ef225
eva -c
```

`eva history` lists the chats of this folder from Claude Code, Codex, OMP, Pi, opencode and Hermes. `carry` copies one of them, by the first characters of its ID. The old one stays as it is. In a small chat that we had carried over, we asked "What did we want to do today? Do the first one.":

```text
$ eva history
7b0ef2256536  Claude Code  2026-12-25 19:57  Why does the coupon test fail?

Today's two tasks were:
1. Repair total() in src/cart.js so coupons only discount the goods, not shipping.
2. Add a test of its own for shippingFor().

Done (task 1): …

● Done · 24 s · 10 steps · 1 file +1 −1 · tests passed
```

## There and here

| You know | With Eva |
|---|---|
| `claude`, `codex` | `eva` |
| `claude -p "…"`, `codex exec "…"` | `eva run "…"` |
| `claude -c`, `claude -r` | `eva -c`, `eva -r` |
| `/clear` | `/new`, and `/clear` works too |
| `/compact`, `/model`, `/review`, `/init` | the same |
| Plan mode | `/plan` and the task |
| `Shift+Tab` | the same: it changes how often Eva asks |
| `@file` | names the file, and Eva opens it when she needs it |
| `!command` | the same |
| `/exit` | the same, or Ctrl+D |
| `Esc`, twice `Esc` | the same on the empty line: stop, go back to an earlier message |
| `--dangerously-skip-permissions` | `--yolo` (in a script, after the one yes on this computer or with `EVA_FULL_ACCESS=understood`, see [Scripts and CI](scripts-and-ci.md#when-it-goes-differently)) |

## When it goes differently

**You want to keep your plan.** Your ChatGPT plan works with Eva's own tools, through the Codex that you are signed in to. A Claude plan works through Claude Code: Eva starts it on the page and in Work. [Use a key or a plan](use-a-key-or-a-plan.md).

**The hooks and MCP servers of the project do nothing.** Eva's own agent never starts them. An MCP server that you want, you [connect once](connect-an-app.md), and it works in every project. When Eva starts Claude Code, Codex or OMP for you, their hooks run after you [trust the folder](why-she-asks.md#do-you-trust-this-folder).

**Two rule files.** With both `AGENTS.md` and `CLAUDE.md` in a folder, Eva reads `AGENTS.md`.

**You used Goose or Gemini CLI.** Eva does not find their chats. A `GEMINI.md` or `.goosehints` she reads only when you name it, for example `@GEMINI.md`. Put your rules into `AGENTS.md`, and every agent finds them there. Your key works here too: [Use a key or a plan](use-a-key-or-a-plan.md).

## Next

- [Bring earlier chats along](bringing-chats-along.md), also from ChatGPT and Claude on the web
- [In the terminal](everyday.md)
