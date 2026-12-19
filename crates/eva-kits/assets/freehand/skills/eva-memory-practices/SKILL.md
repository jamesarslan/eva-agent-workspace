---
name: eva-memory-practices
description: "Use Eva's opt-in global and folder-scoped memory (constraints, decisions, procedures, lessons) safely across harnesses."
license: LicenseRef-MITNC-1.0
metadata:
  source: eva
  version: "0.1.0"
---

# Eva Scoped Memory & Best Practices

When working inside an Eva project or Work session where scoped memory has been opted in by the user:

1. **Recall first (`eva_memory_search`)**:
   - Pass `folder` (the project directory) and a concise `query` before making architectural or workflow changes so folder-specific constraints, decisions, procedures, and past lessons inform your plan.
   - Use `eva_memory_scope_list` to see whether global or folder memory is enabled for this workspace.

2. **Record validated learnings (`eva_memory_record`)**:
   - Store only durable, actionable takeaways using one of four kinds:
     - `constraint` — hard boundaries, protected files, invariants, safety rules
     - `decision` — architectural or library choices made for the folder
     - `procedure` — verified build, test, or release verification steps
     - `lesson` — concrete pitfalls resolved during work
   - Keep `title` short and `body` focused on future behavior. Never duplicate transient chat chatter.

3. **Rate usefulness (`eva_memory_rate`)**:
   - When a recalled entry directly prevents a mistake or speeds up verification, mark `helpful: true`. If an entry is obsolete or misleading, mark `helpful: false`.

4. **Strict secret hygiene**:
   - NEVER record API keys, tokens, passwords, private certificates, `.env` contents, or private host credentials. Eva rejects entries matching secret patterns.
