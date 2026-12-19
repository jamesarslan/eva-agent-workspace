---
name: eva-plan-and-ask
description: "Gather evidence first, ask batched clarifying questions via eva_ask_user, and write a concrete plan before risky or ambiguous edits."
license: LicenseRef-MITNC-1.0
metadata:
  source: eva
  version: "0.1.0"
---

## When to use

- Before making multi-file, architectural, destructive, or ambiguous changes.
- Whenever requirements have 2 or more real design choices, delivery options, or fallback strategies.
- Whenever FreeHand is running in read-only planning mode (`EVA_FREEHAND_MODE=plan`).

## Step 1: Evidence-first reconnaissance

Inspect the repository before asking questions or writing a plan:

1. Read `AGENTS.md`, manifest files, and the specific modules related to the request.
2. Run read-only checks (`git status --short --branch`, `git log --oneline -10`, `rg` searches) to confirm existing patterns, naming, and test commands.
3. Never ask the user anything you can verify directly from files in the workspace.

## Step 2: Batch clarifying questions via `eva_ask_user`

When real ambiguity remains, pause once and bundle 2 to 4 focused questions into a single `eva_ask_user` call instead of asking one question per turn.

Check the schema once if needed:

```bash
freehand mcp tools eva eva_ask_user
```

Provide concise options with a recommended default and `multi_select: true` when checkboxes fit:

```bash
freehand mcp call eva eva_ask_user '{
  "title": "Clarify delivery and scope",
  "questions": [
    {
      "id": "delivery",
      "header": "Delivery",
      "question": "How should this change be delivered?",
      "multi_select": false,
      "options": [
        {"label": "Minimal patch", "description": "Smallest safe change with unit tests", "recommended": true},
        {"label": "Full refactor", "description": "Restructure shared helpers across modules"}
      ],
      "allow_other": true
    },
    {
      "id": "checks",
      "header": "Verification",
      "question": "Which optional checks should run before finishing?",
      "multi_select": true,
      "options": [
        {"label": "Unit tests", "description": "Fast crate or package tests", "recommended": true},
        {"label": "Integration suite", "description": "Slower end-to-end checks"}
      ],
      "allow_other": false
    }
  ]
}'
```

Handling timeouts and standalone runs:

- If `eva_ask_user` returns a pending-question token (turn-pause flow for human waits longer than 120 seconds), stop the turn cleanly and wait for the user's reply before continuing.
- If the `eva` MCP server is unavailable (standalone FreeHand outside Eva), present the same numbered multi-question bundle directly in your reply, clearly marking the recommended default for each question.

## Step 3: Write a concrete plan before editing

Before touching files on non-trivial work, output a tight, actionable plan:

1. **Goal and scope**: what changes and what stays untouched.
2. **Files to touch**: exact paths and the role of each change.
3. **Risks and rollback**: data safety, backwards compatibility, and anything irreversible.
4. **Verification**: exact build, test, and lint commands that will prove the change works.

In read-only planning mode (`EVA_FREEHAND_MODE=plan`), never attempt file writes or mutating shell commands; stop after presenting the plan and wait for approval.
