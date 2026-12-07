---
description: "Distill durable lessons and notes from this session and save them to Eva memory or an Eva Space."
---

Distill high-signal, durable knowledge from the current session and sync it to Eva via MCP (`eva` or `eva-core`):

1. Search existing Eva memory first (`freehand mcp call eva eva_memory_search '{"query":"..."}'`) so you do not create duplicate entries.
2. Extract only durable, non-sensitive facts: architecture decisions, recurring pitfalls, verified commands, or concise session notes. Never store secrets, tokens, passwords, or private credentials.
3. Save concise factual memories via `eva_memory_remember` and/or structured multi-paragraph reports via `eva_spaces_save` (inspect each tool schema with `freehand mcp tools eva <tool>` if unsure of arguments).
4. Report exactly what was saved and where, or note if the Eva MCP server is unavailable.

Topic or notes to sync:
$ARGUMENTS
