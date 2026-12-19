---
name: eva-plugins
description: "Discover and call connected Eva plugins lazily via FreeHand MCP while honoring read-only policies and materialized attachments."
license: LicenseRef-MITNC-1.0
metadata:
  source: eva
  version: "0.1.0"
---

## When to use

- Interacting with connected external services through Eva plugins (issue trackers, repositories, messaging, email, calendars, 3D tools, or custom MCP servers).
- Checking which plugin accounts are configured, ready, or restricted to read-only access.

## Lazy discovery workflow

Avoid loading every plugin schema up front. Discover only the plugin account and tool you need for the current step.

### Pattern A: Unified Eva MCP server (`eva` or `eva-core`)

1. List connected plugin accounts and their status (`ready`, `read_only`, `allowed_tools`):

```bash
freehand mcp call eva eva_plugins_list '{}'
```

2. Load tool schemas for one specific account:

```bash
freehand mcp call eva eva_plugin_load '{"account": "<account-id-or-name>"}'
```

3. Invoke a single tool through Eva (Eva injects credentials from its vault so FreeHand never sees raw tokens):

```bash
freehand mcp call eva eva_plugin_call '{
  "account": "<account-id-or-name>",
  "tool": "<tool-name>",
  "arguments": {}
}'
```

### Pattern B: Direct per-plugin MCP server (e.g. ACP `eva-plugin-<id>`)

When a plugin is attached directly as its own MCP server in `<mcp_servers>`:

```bash
freehand mcp tools <server>
freehand mcp tools <server> <tool>
freehand mcp call <server> <tool> '<json>'
```

## Read-only and approval discipline

1. Respect each account's `read_only` flag and `allowed_tools` allowlist. Do not retry a blocked write tool expecting a different outcome.
2. Before any external side effect (sending email or chat messages, creating or merging pull requests, deleting remote records, mutating cloud state):
   - Prefer `eva_draft_queue` when drafting outbound messages for review, or confirm explicitly with the user via `eva_ask_user`.
3. Never ask the user to paste API keys or passwords into bash commands or chat logs. If a plugin reports missing credentials, direct them to configure it via `eva plugins` or the Eva Plugins page.

## Handling materialized large attachments

When a plugin tool returns a large response (>32 KiB) or binary attachment (such as `.pdf`, `.xlsx`, `.csv`, `.png`, or large JSON), Eva materializes it to a local cache file and returns a short preview plus the file path:

- Do **not** `cat` the whole file into stdout.
- Inspect it selectively with targeted commands (`head`, `wc -l`, `jq`, or a short Python script that prints only the fields or rows you need).
- Cite the exact file path and extracted summary in your final response.
