# Plugins

Plugins connect Eva to external services that speak the Model Context Protocol (MCP). You add named accounts with `eva plugins`, choose which tools may run without asking, and attach those accounts in terminal chats (`eva chat`, `eva run`) or daemon chats (`eva-d`).

## Listing accounts and the catalogue

List the plugin accounts you have already added:

```sh
eva plugins
```

(`eva plugins list` prints the same list.)

Browse the built-in catalogue of `32` services, or filter it by a word:

```sh
eva plugins catalogue
eva plugins catalogue github
```

Account metadata (service ID, account name, non-secret fields, and allowed tool names) is stored in `<EVA_HOME>/integrations.json`. Secrets are never written to that file; they are stored in your operating system's credential vault (Secret Service on Linux, Keychain on macOS, Credential Manager on Windows). If no system vault is available, Eva refuses to save the secret rather than falling back to plain text on disk.

## Adding and removing an account

Add a named account for a service from the catalogue:

```sh
eva plugins add github work
```

For services with non-secret fields (such as a host URL or workspace name), pass them with `--field KEY=VALUE` (may be repeated). `--field` is never used for secrets; secrets are read without echo from the terminal or from standard input.

Remove an account and delete its secrets from the system credential vault:

```sh
eva plugins remove github work
```

## Listing and allowing tools

By default, every tool on a new plugin account asks before running.

Connect to a saved account and list the tools its MCP server offers:

```sh
eva plugins tools work
```

Allow specific tools on an account to run without asking:

```sh
eva plugins allow work list_issues get_issue
```

Or allow every tool that the plugin server marks as read-only (`annotations.readOnlyHint = true`):

```sh
eva plugins allow work --read-only
```

The server's read-only annotation is advice only; your stored allowlist in `integrations.json` is what Eva enforces.

Stop allowing one or more tools, or clear the allowlist for an account:

```sh
eva plugins disallow work get_issue
eva plugins disallow work --all
```

`<ACCOUNT>` in `tools`, `allow`, and `disallow` accepts the saved account name, label, service ID, or account ID.

## Using plugins in `eva chat` and `eva run`

In terminal sessions, plugins are off unless you pass `--plugin` or `--plugins`:

- `--plugin <ACCOUNT>` — enable one saved plugin account (may be repeated).
- `--plugins` — enable all saved plugin accounts.
- `--allow-tool <ACCOUNT>:<TOOL>` — allow one plugin tool to run without asking for this run only (may be repeated).

Examples:

```sh
eva chat --plugin work
eva run --plugins --allow-tool work:list_issues "Summarize the five newest open issues"
```

Any plugin tool not in the account's saved allowlist (and not passed with `--allow-tool`) asks for your approval before running.

## Using plugins in `eva-d` chat

In daemon harness mode (`chat_engine = "harness"`), each agent's plugin access is controlled by `[agents.<id>].plugins` in `<EVA_HOME>/eva.toml`:

- `plugins = ["all"]` — attach all saved plugin accounts.
- `plugins = ["acct-1", "acct-2"]` — attach only the listed account IDs.
- `plugins = []` — attach no plugins.

If `[agents.<id>].plugins` is not set:

- The main assistant (`eva`) and read-only agents default to `["all"]`.
- The run monitor (`sentinel`) and other agents (such as `forge`) default to `[]`.

Example in `<EVA_HOME>/eva.toml`:

```toml
[agents.eva]
plugins = ["all"]

[agents.forge]
plugins = ["github-work"]
```

When an agent calls a plugin tool that is not on the account's allowlist, the chat pauses and shows an inline approval card. See [Safety](safety.md).

## What each kind of plugin needs on this computer

Each entry in the catalogue uses one of three transports:

| Kind | Count | How Eva reaches it | What it needs on this computer |
|---|---|---|---|
| Hosted over HTTPS (`http`) | 9 | Streamable HTTP (`eva-mcp`) to the provider's hosted MCP endpoint (for example `github`, `linear`, `stripe`, `cloudflare`, `context7`, `exa`, `firecrawl-cloud`, `huggingface`, `vapi`). | Network access and the service's account key if required. No local runtime needed. |
| Local program over `stdio` | 22 | Starts a local subprocess and speaks MCP over standard input/output. | The required command on `PATH`: `npx` (Node.js) for 13 services, `uvx` (uv / Python) for 5 services, or `python` for 4 built-in local scripts. |
| Not a tool server (`none`) | 1 | Used by mail triggers rather than MCP (`imap`). | An IMAP account and key. |

Before starting a `stdio` plugin, Eva checks `PATH` for the required local program and returns a clear error if it is not installed.
