---
name: eva-verify-and-ship
description: "Track milestones with eva_todo_update, verify changes with real test and diff checks, scan for secrets, and ship clean commits."
license: LicenseRef-MITNC-1.0
metadata:
  source: eva
  version: "0.1.0"
---

## When to use

- On any substantive coding, configuration, or refactoring task from start to finish.
- After editing code and before reporting work done, committing, or opening a pull request.

## Step 1: Keep a live checklist with `eva_todo_update`

For tasks with 3 or more distinct steps, maintain a short milestone list (3 to 8 concrete items) via `eva_todo_update` when the Eva MCP server is available:

```bash
freehand mcp call eva eva_todo_update '{
  "items": [
    {"id": "inspect", "title": "Inspect existing tests and config", "status": "done"},
    {"id": "implement", "title": "Implement parser changes", "status": "in_progress"},
    {"id": "verify", "title": "Run tests, lint, and diff check", "status": "pending"}
  ]
}'
```

Update statuses as milestones actually complete rather than ticking everything off at the end.

## Step 2: Run deterministic verification

Find the real project commands from `AGENTS.md`, the package manifest, or CI workflows. Run checks in order: targeted tests, full test suite, linter, then build/typecheck.

Preserve real exit codes by logging to a temp file rather than piping directly into `tail`:

```bash
<command> > /tmp/eva-check.log 2>&1; rc=$?; echo "exit=$rc"; tail -n 40 /tmp/eva-check.log
```

Rules for honest verification:

- A check counts only if it ran after your last edit and printed `exit=0` with real test/build output (`0 tests` means not run).
- Never silence failures with `|| true`, deleted tests, skipped assertions, or weakened lint rules.
- If a check cannot run (missing tool, offline service), report it explicitly as not run with the exact reason.

## Step 3: Review diff and scan for secrets

Before declaring done, inspect every change you made:

```bash
git --no-pager status --short --branch
git --no-pager diff --stat
git --no-pager diff --check
git --no-pager diff
```

Verify all of the following:

- No debug prints, scratch files, or unrelated edits slipped in.
- No API keys, tokens, passwords, private keys, or private names/emails/IPs appear in code, tests, fixtures, or docs. Use neutral examples (`demo-repo`, `example.com`, `127.0.0.1:8080`).
- Run the repository's gate or secret-scan command (such as `gates/run.sh` or `wb scan .`) when available.

## Step 4: Clean commit and PR hygiene

Commit, push, or open a pull request only when explicitly asked:

1. Stage explicit file paths (`git add path/a path/b`); avoid `git add -A` so untracked scratch files are never committed by accident.
2. Keep one logical topic per commit with a clear imperative subject line.
3. Never run destructive history rewrites (`git push --force`, `git reset --hard`, `git clean -fd`, `git commit --no-verify`) without an explicit user request.

## Final report format

Report exact commands run and observed outcomes:

- Commands run: `<command> -> passed/failed (<summary>)`
- Not verified: `<what could not run, or "none">`
- Changed files: `<short list>`
