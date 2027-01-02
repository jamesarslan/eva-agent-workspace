---
name: eva-workspace
description: "Use Eva MCP workspace batteries, project AGENTS.md conventions, and git worktree isolation from Microsoft FreeHand."
license: MIT
metadata:
  source: eva
  version: "0.1.0"
---

## When to use

- Working inside an Eva-managed workspace or alongside a running Eva daemon.
- Discovering projects, checking or launching Workbench runs, searching Eva memory, saving notes, or reading web pages through Eva MCP.
- Making a chart, a schedule picture, a simple drawing or a printable PDF for a reply.
- Isolating multi-file or parallel work with Git worktrees.

## Discovering and calling Eva MCP tools

FreeHand keeps tool schemas out of context until needed. Discover the Eva MCP server name from `<mcp_servers>` in your session context (usually `eva` in standalone setups or `eva-core` when attached via ACP), then inspect and call tools lazily through `bash`:

```bash
freehand mcp tools eva
freehand mcp tools eva eva_runs_list
freehand mcp call eva eva_runs_list '{}'
```

Use these Eva batteries by job:

| Tool | Purpose |
| --- | --- |
| `eva_create_visual` | Return a PNG chart, table, simple illustration or PDF from supplied data. Leave out paths and recipients. |
| `eva_projects_list` | List registered Eva projects and workspace paths |
| `eva_runs_list` | Check active, paused, and recent Workbench runs |
| `eva_runs_show` | Look at one run, or wait until it stops working |
| `eva_runs_start` | Start a Workbench builder or planning run (approval-gated) |
| `eva_runs_reply` | Reply to or approve a paused Workbench run |
| `eva_memory_search` | Search saved workspace facts and prior decisions |
| `eva_memory_remember` | Store durable lessons or facts worth keeping across sessions |
| `eva_spaces_save` | Save structured notes, plans, or reports to an Eva Space |
| `eva_web_read` | Fetch clean readable text from a URL (for example `https://example.com/docs`) |
| `eva_web_search` | Search the web for documentation or release notes |
| `eva_draft_queue` | Queue an outbound message or action for human approval |
| `eva_todo_update` | Update the live milestone checklist shown in Eva |

Pass `--timeout 120` on slow MCP calls when waiting on remote reads or builds. Never dump raw secrets into shell arguments or logs.

## Repository and AGENTS.md conventions

1. Read `AGENTS.md` (and `CLAUDE.md` if present) at the repository root before editing anything.
2. Follow the repository's documented build, test, lint, and formatting commands verbatim instead of guessing.
3. Respect boundaries: never edit unrelated files, never weaken checks or tests, and keep examples neutral (`demo-repo`, `example.com`, `127.0.0.1:8080`).
4. Never touch `~/.freehand/auth.json` or copy vendor credentials between directories.

## Git worktree isolation

When working on an isolated feature, refactor, or parallel branch without disturbing the main checkout:

```bash
git status --short --branch
git worktree add ../demo-repo-wt-<topic> -b feat/<topic>
```

- Keep all edits and tests inside the worktree directory.
- Do not touch untracked or dirty files in the primary worktree that belong to the user.
- After merging or abandoning the branch, remove the temporary worktree cleanly with `git worktree remove ../demo-repo-wt-<topic>` only when asked or when you created it for scratch verification.
