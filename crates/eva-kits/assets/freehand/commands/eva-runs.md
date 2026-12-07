---
description: "Inspect and manage Eva Workbench runs via Eva MCP."
---

Use the Eva MCP server (`eva`, or `eva-core` if attached via ACP) to inspect and manage Workbench runs:

1. Call `freehand mcp call eva eva_runs_list '{}'` to list active, paused (`awaiting_approval`), and recent runs.
2. Summarize each relevant run clearly: run ID, project/repo, status, current stage, and whether it is waiting on user approval or input.
3. If the arguments below ask to start a new run (`eva_runs_start`) or reply/approve an existing run (`eva_runs_reply`), inspect that tool's schema with `freehand mcp tools eva <tool>` first, confirm any risky or ambiguous action via `eva_ask_user`, and report the resulting run ID and status honestly.

Request:
$ARGUMENTS
