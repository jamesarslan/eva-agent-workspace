# Plugins

Plugins connect Eva to external services that speak the Model Context Protocol (MCP). You add named accounts with `eva plugins`, choose which tools may run without asking, and attach those accounts in terminal chats (`eva chat`, `eva run`) or daemon chats (`eva-d`).

## Listing accounts and the catalogue

List the plugin accounts you have already added:

```sh
eva plugins
```

(`eva plugins list` prints the same list.)

Browse the 35 services in the built-in catalogue or filter them by keyword.

```sh
eva plugins catalogue
eva plugins catalogue github
```

Account metadata (service ID, account name, non-secret fields, harness enablement, and allowed tool names) is stored in `<EVA_HOME>/integrations.json`. Both `eva` and `eva-d` default to `~/.eva-runtime` when `EVA_HOME` is unset (falling back to `~/.eva` only if `~/.eva` already holds an existing store and `~/.eva-runtime` does not). Secrets are never written to `integrations.json`: they go into your operating system's credential vault (Secret Service on Linux, Keychain on macOS, Credential Manager on Windows). On headless servers, containers, or SSH sessions where no OS credential vault is reachable, Eva falls back cleanly to an owner-only (`mode 0600`) `<EVA_HOME>/plugin-secrets.json` file separate from `integrations.json`.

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

`<ACCOUNT>` in `tools`, `allow`, `disallow`, `enable`, `disable`, and `test` accepts the saved account name, label, service ID, or account ID.

## Testing accounts and enabling per coding agent

Check whether a saved account has its non-secret settings, stored credentials, and local launcher (`npx`, `uvx`, `python`, or HTTPS endpoint) ready:

```sh
eva plugins test work
```

Switch a saved plugin account on or off for a specific coding agent (`freehand`, `claude`, `codex`, `omp`, `pi`, `opencode`, `hermes`):

```sh
eva plugins enable work freehand
eva plugins disable work freehand
```

## Managing plugins in the web interface

Open **Plugins**, choose a service and fill in the account details. Under **Available in**, select the engines that may use this account. **Eva Native** applies to interactive chats and respects the agent settings in `eva.toml`. Accounts from earlier releases keep their existing access until you change it. Routines and terminal commands select their accounts separately.

The **read-only mode** switch appears when the service supports it. For example, Google Workspace can hide tools that make changes. Playwright has no such switch. Tool approvals are a separate choice. Eva asks by default, and you can explicitly let it run all tools that the plugin labels read-only. Those labels come from the plugin and can be wrong.

Choose **Save & Connect** to save the account and load its tools. A local plugin may download its server on first use. If the list fails to load, check the instructions for that plugin and select **Retry loading tools**. Under **Tool permissions**, turn on **May run without asking** only for tools you trust, then choose **Save**. **Test connection** checks the account and server without changing those permissions.

For a long list, choose **Select all** to include every tool currently shown for that
account, including tools that can change or delete data. Review the selection and press
**Save**. Those tools can run without asking, subject to the agent's other permissions.
Tools added later still need approval. **Clear all** followed by **Save** removes these
account grants. To replace a mixed selection with read-only tools, choose **Clear all**,
then **Allow tools marked read-only**, then **Save**. Expand **Full description** for
the complete text supplied by a tool.

Saving replaces the account's whole list. If the last account report includes
approvals for tools that are hidden now, Eva shows their names and asks before
removing them. Cancel to leave the saved list alone.

An older account may say **FreeHand chat only**. Editing its label keeps that
choice. Giving FreeHand access in a project is a separate decision.

![Assistant selection and individual tool permissions for a demo plugin](images/plugins.png)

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

In daemon harness mode (`chat_engine = "harness"`), `[agents.<id>].plugins` in `<EVA_HOME>/eva.toml` controls which accounts an agent can use. Turning off **Eva Native** for a saved account removes it from interactive chats even when this setting allows it.

- `plugins = ["all"]` — attach all enabled plugin accounts.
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

When an agent calls a plugin tool that is not on the account's allowlist, the chat pauses and shows an inline approval card. Calling `use_plugin_tool` in Eva Native automatically loads the plugin account if it has not been loaded yet in that turn, and remembers an approved plugin tool for the rest of the turn. On the approval card, you can click **Approve** for that step or **Allow for this chat** to let that plugin tool run without re-prompting for the rest of the current chat thread (new chats still ask). See [Safety](safety.md#allowing-a-tool-for-one-chat).

## Free web search

In **Plugins**, choose **Free web search (Exa)** under **Search**. Select the agents you want to use, choose **Save & Connect**, and review `web_search_exa` under **Tool permissions**. This optional plugin needs no API key, sign-in or local software.

To add the same plugin from a terminal and check the available tools, run

```sh
eva plugins add free-search web
eva plugins tools free-search-web
```

Eva sends each query to [Exa](https://github.com/exa-labs/exa-mcp-server) at `https://mcp.exa.ai/mcp?tools=web_search_exa`. Keep private details out of queries and treat results as untrusted web content. Exa may limit free searches. The separate `exa` plugin still supports an optional API key and a broader set of tools.

## Browser tests for a local app

Start your app, then open **Plugins → Browser → Eva Browser Tests (built-in Rust)**.
Enter its local address, such as `http://127.0.0.1:3000`. Choose **Eva** and save.
The plugin needs Chrome, Chromium or Edge. It starts the browser with a new profile for
each check, so existing tabs, cookies and sign-ins stay separate. On macOS,
Eva asks Chromium to use an in-memory test keychain for that profile.

In Eva Native Chat, ask Eva to check the text on `/about` or to take a phone screenshot
of `/`. The tools accept a path on the configured app. `browser_check` reports the title,
visible text, whether expected text appeared and whether the page overflows horizontally.
`browser_screenshot` also returns a PNG. The app can run scripts and make requests, so
only connect a development server you trust. These tools use normal tool approvals.
For interactive, multi-step flows, select Playwright instead.

## Blender

The `blender` service starts the MCP server that Blender Lab publishes ([documentation](https://www.blender.org/lab/mcp-server/), release `v1.0.3`, GPL-3.0-or-later). Use it to make and render 3D scenes, export models such as `.glb`, inspect `.blend` files, and look up the Blender Python API and the Blender manual.

Install Blender 5.1 or newer and uv on the computer running Eva. Check that `uvx --version` works in a terminal. Restart Eva if you just installed uv. No sign-in or key is needed.

In **Plugins → Blender**, leave the program field blank to use `blender` on your `PATH`. On Windows you can also paste the folder containing `blender.exe` or the full path from File Explorer. Eva removes surrounding quotes and adds `blender.exe` to a folder path, including a folder saved by an earlier release. On macOS or Linux use the full executable path. Eva passes this value to the server as `BLENDER_PATH`.

In PowerShell, quote the whole field so spaces stay in the path.

```powershell
eva plugins add blender studio --field 'blender_path=C:\Program Files\Blender Foundation\Blender 5.3'
eva plugins tools blender-studio
```

On macOS, use the executable inside the app.

```sh
eva plugins add blender studio --field blender_path=/Applications/Blender.app/Contents/MacOS/Blender
eva plugins tools blender-studio
```

**Tool permissions** lists the tools offered by Blender Lab's server. You can load this list with Blender closed. The first launch fetches the server from projects.blender.org. If that download times out, run the following command once in a terminal to populate the uv cache. Press Ctrl+C when it starts waiting for input, then try loading the tools again.

```sh
uvx --from 'git+https://projects.blender.org/lab/blender_mcp.git@v1.0.3#subdirectory=mcp' blender-mcp
```

It works on a server with no screen. Tools whose names end in `_for_cli` (such as `execute_blender_code_for_cli` and `get_blendfile_summary_datablocks_for_cli`) start `blender --background` themselves for each call, and `search_api_docs`, `search_manual_docs` and `get_python_api_docs` need no Blender at all. The other tools (such as `execute_blender_code`, `get_objects_summary`, `render_viewport_to_path`, the screenshot tools and the `jump_to_*` tools) work with a Blender that is already running with Blender Lab's MCP add-on turned on, by default on `localhost` port `9876`. Without a screen, start one with `blender --background --online-mode --command blender_mcp --host 127.0.0.1 --port 9876` (Blender 5.3+ requires `--online-mode` for the add-on's socket check).

**Warning:** the code tools (`execute_blender_code`, `execute_blender_code_for_cli`) run any Python inside Blender with your rights, so they can read, change or delete your files. Keep them asking permanently (if you are iterating on a scene in one chat, use **Allow for this chat** on the approval card instead of adding them to the permanent allowlist). Allow only the documentation and summary tools by name:

```sh
eva plugins allow blender-studio search_api_docs search_manual_docs get_python_api_docs \
  get_blendfile_summary_datablocks_for_cli get_blendfile_summary_missing_files_for_cli \
  get_blendfile_summary_of_linked_libraries_for_cli get_blendfile_summary_path_info_for_cli \
  get_blendfile_summary_usage_guess_for_cli
```

With a running Blender, the same summary tools without `_for_cli`, `get_objects_summary` and `get_object_detail_summary` only read as well.

Do not use `eva plugins allow blender-studio --read-only` for this server: it marks `render_viewport_to_path`, which writes an image file, and the screenshot tools as read-only, so they would run without asking too.

In chat, the list of plugins Eva can load names it with its one-line summary (as `blender` in `eva-d` chat, by account name such as `blender-studio` in `eva chat` and `eva run`), and Eva auto-loads its tools when a request needs Blender. Rendered images saved under `<EVA_HOME>/blender-workspace` or `<EVA_HOME>/artifacts` display inline in Web Chat with lightbox zoom (via `send_file`, `eva_send_file`, or automatic turn detection), even when Telegram is not set up. Eva waits up to 60 seconds for one tool call, so a long render may need to be split or made smaller.

## What each kind of plugin needs on this computer

Each entry in the catalogue uses one of three transports:

| Kind | Count | How Eva reaches it | What it needs on this computer |
|---|---|---|---|
| Hosted over HTTPS (`http`) | 10 | Streamable HTTP (`eva-mcp`) to the provider's endpoint, including `free-search` and `exa`. | Network access and the service's account key if required. No local runtime needed. |
| Local program over `stdio` | 24 | Starts a local subprocess and speaks MCP over standard input/output. | 13 services use `npx` (Node.js), 6 use `uvx` (uv), 4 use `python`, and `eva-browser` uses Eva with Chrome, Chromium or Edge. |
| Not a tool server (`none`) | 1 | Used by mail triggers rather than MCP (`imap`). | An IMAP account and key. |

Before starting a `stdio` plugin, Eva checks `PATH` for the required local program and returns a clear error if it is not installed.
