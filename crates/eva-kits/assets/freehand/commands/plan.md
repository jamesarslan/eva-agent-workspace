---
description: "Research the repository, ask batched clarifying questions via eva_ask_user, and write a concrete plan without modifying files."
---

Follow the `eva-plan-and-ask` skill strictly in **read-only** mode. Do not modify, create, or delete any repository files.

1. Inspect the repository first (`AGENTS.md`, `git status --short --branch`, relevant source files, and existing tests) to gather evidence.
2. If genuine design, scope, or delivery ambiguity remains, call `eva_ask_user` once (via `freehand mcp call eva eva_ask_user ...` when available, or present a single numbered multi-question bundle with recommended defaults if standalone) with 2 to 4 concise questions.
3. Output a concrete, file-referenced implementation plan covering:
   - Goal and boundaries (what changes and what stays untouched)
   - Exact files to edit or add and why
   - Risks, backwards compatibility, and rollback notes
   - Exact verification commands (tests, lint, build)
4. Stop after presenting the plan and wait for confirmation before making edits.

Task:
$ARGUMENTS
