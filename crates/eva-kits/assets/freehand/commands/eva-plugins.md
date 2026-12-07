---
description: "List connected Eva plugins and inspect or exercise plugin tools lazily via FreeHand MCP."
---

Follow the `eva-plugins` skill to inspect and work with connected Eva plugins cleanly:

1. Call `freehand mcp call eva eva_plugins_list '{}'` (and check `<mcp_servers>` / `freehand mcp list` for any direct per-plugin MCP servers).
2. Summarize each configured plugin account: ID, name, service, ready state, and whether it is `read_only`.
3. If the arguments below name a plugin or read-only action, load only that plugin's tools with `eva_plugin_load` (or `freehand mcp tools <server>`) and execute the requested read-only inspection via `eva_plugin_call`.
4. Never trigger external write side effects (sending messages, mutating remote issues/repos/cloud resources) without explicit confirmation or `eva_draft_queue`, and inspect any materialized large attachment file selectively instead of printing raw bytes.

Request:
$ARGUMENTS
