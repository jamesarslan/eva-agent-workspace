# Plugins

Plugins connect Eva to external services that speak the Model Context Protocol (MCP). You add named accounts with `eva plugins`, choose which tools may run without asking, and attach those accounts in terminal chats (`eva chat`, `eva run`) or daemon chats (`eva-d`).

## Listing accounts and the catalogue

List the plugin accounts you have already added:

```sh
eva plugins
```

(`eva plugins list` prints the same list.)

Browse the 37 services in the built-in catalogue or filter them by keyword.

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

Eva Native and terminal chats ask before running a tool on a new account. FreeHand can run tools on an enabled server without asking. OMP and native Pi Chat each need a separate tool selection.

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

Open **Plugins**. Under **Quick setup**, choose a service and review its requirements. A hosted service needs network access. Local packages run on the computer hosting Eva. The setup guide checks for missing launchers and links to installation instructions. Choose **Check again** after installing a dependency. A successful launcher check does not verify the provider, browser or application.

Enter an account name and any required settings. Web accounts start with sharing off. For browser, search and Blender plugins, expand **Permissions and sharing** to change the defaults. You can connect and inspect the tools before enabling an engine. Earlier accounts keep their existing switches. Routines and terminal commands select their accounts separately.

Under **Chat access**, choose an agent and engine to preview which saved accounts its policy allows. Changing this preview leaves permissions alone. **Review** opens one account and requests its current tool list. Search by service, account or tool name. Saved permissions and the latest connection check appear separately. Check engine installation and sign-in under **Models → Agents**.

| Chat engine | How to share an account |
|---|---|
| Eva Native | Turn on **Eva Native**. The agent can request tools on the account and asks for approval when required. |
| Default FreeHand Chat | **FreeHand** shares the entire server through ACP, subject to agent policy. FreeHand can call its tools without asking. Saved CLI profiles and the text fallback receive no direct plugin links. |
| OMP Chat | Select the **OMP** column in **Choose Chat tools**. See the steps below. |
| Native Pi Chat | Select the **Pi** column in **Choose Chat tools** and use an API connection. Pi starts with no tools. |
| Claude, Codex, Antigravity and Classic | Eva does not attach these accounts to Chat. Switches labelled **project** save separate project launch preferences. |

These settings do not attach plugin accounts to Work. Enabled custom MCP servers follow agent policy in Eva Native and default FreeHand Chat. OMP and Pi Chat sharing covers catalogue accounts only.

[FreeHand ACP](https://github.com/microsoft/FreeHand/blob/main/docs/acp.md#trust-and-permissions) runs commands through its shell. Eva’s per-tool approval checkboxes do not limit FreeHand. Only share servers you trust as a whole. Eva withholds catalogue accounts and custom servers from FreeHand in Safe or Plan mode, sandboxed projects, and read-only or draft agents. The core Eva connection remains available for questions and checklists. Settings and servers in FreeHand’s own profile are separate. On Windows, run Eva and FreeHand together in WSL.

The **read-only mode** switch appears when the service supports it. For example, Google Workspace can hide tools that make changes. Playwright has no such switch. Tool approvals are a separate choice. Eva asks by default, and you can explicitly let it run all tools that the plugin labels read-only. Those labels come from the plugin and can be wrong.

Choose **Save & Connect** to save the account and load its tools. A local plugin may download its server on first use. If the list fails to load, check the instructions for that plugin and select **Retry loading tools**. **Test connection** checks the account and server without changing those permissions.

### Choose Chat tools

Open the account or choose **Review** in **Chat access**. After its list loads, select **Choose Chat tools**.

- **Allow** gives the account permission to run that tool without asking. Account permission alone does not share the tool with OMP or Pi.
- **OMP** and **Pi** each select a Chat engine. Checking either also selects **Allow**. Clearing **Allow** removes both selections.
- Search for a tool by name. Open its row to see the exact name and description. Each column has a menu to add read-only tools, add all shown tools or clear the shown selection. Adding read-only tools keeps existing selections, including writes.
- Review the counts and select **Save changes**. The account and both Chat selections save together. If another window changed the choices, reopen the review. Unlisted tools keep their existing permissions. Tools added later start off.

For example, to read a repository file in OMP, give the GitHub account read access to Contents for that repository. Look for `get_file_contents` and select **OMP** on that row. Save, check the selected agent in **Chat access**, then ask OMP Chat to read the README.

### Individual permissions

Expand **Individual permissions** for separate controls, including **Stop sharing** for each engine. If the tool list is unavailable, you can still stop sharing saved tools.

For a long list, choose **Select all** to include every tool currently shown for that
account, including tools that can change or delete data. Review the selection and press
**Save**. Those tools can run without asking, subject to the agent's other permissions.
This does not enable engines or share additional tools with OMP or Pi Chat. In **Chat access**,
each preview shows how many shared tools match the agent policy and current list.
Tools added later still need approval. **Clear all** followed by **Save** removes these
account grants. To replace a mixed selection with read-only tools, choose **Clear all**,
then **Allow tools marked read-only**, then **Save**. Expand **Full description** for
the complete text supplied by a tool.

Saving in this individual account editor replaces the whole list. If the last account report includes
approvals for tools that are hidden now, Eva shows their names and asks before
removing them. Cancel to leave the saved list alone.

Under **OMP Chat** or **Pi Chat**, use **Select approved tools** or **Select read-only tools** to replace the current selection with tools on the latest list. These buttons leave unverified tools unchecked. Review the count and choose **Save OMP sharing** or **Save Pi sharing**. Each engine has its own selection. **Stop sharing** revokes that engine’s access immediately.

An older account may say **FreeHand chat only**. Editing its label keeps that
choice. Giving FreeHand access in a project is a separate decision.

![Assistant selection and individual tool permissions for a demo plugin](images/plugins.png)

### Sharing tools with OMP Chat

1. Choose **Review** for the account, then **Choose Chat tools**.
2. Select the tools you trust in the **OMP** column, then **Save changes**. Enabling **OMP project** alone never shares a tool with Chat.
3. Use default OMP Chat or an API connection. Shared results go to the selected model. Safe mode and read-only or draft agents also require a server-provided read-only label. Plan mode, sandboxed projects and saved CLI profiles receive no tools through this bridge.
4. Choose **Stop sharing** to revoke access. Removing a tool approval also removes its OMP selection. Reapproving it later requires a fresh selection. Changing the account credentials, settings or read-only mode clears the selection.

Eva starts a separate `eva mcp serve --plugins-only <ACCOUNT_ID>` process for each selected account and adds `--read-only` when needed. Install matching `eva` and `eva-d` binaries together. The helper lists only shared names still approved for that account and checks for changes before each call. Ordinary OMP Chat can still have its own built-in tools. The private API connection runs with those tools disabled.

### Sharing tools with native Pi Chat

1. Install [Pi](https://pi.dev/) on the computer running Eva. In Chat, choose **Pi** and an API connection. A local OpenAI-compatible connection can also work. Eva uses a fresh, private Pi profile for each turn and leaves your regular Pi settings alone.
2. In **Plugins**, choose **Review** for an account, then **Choose Chat tools**. Select the tools you trust in the **Pi** column and choose **Save changes**. OMP sharing and project preferences are independent.
3. Check **Chat access** for the selected agent and Pi. Safe mode and read-only or draft agents require the server’s read-only label. Plan mode receives no plugin tools. Pi Chat is unavailable in sandboxed projects. Results go to the selected model.
4. Choose **Stop sharing** under **Pi Chat** to revoke Pi access alone. Removing a tool approval revokes it for both Pi and OMP. Reapproving a tool does not restore sharing. Changing credentials, settings or read-only mode also clears both selections.

Eva starts `eva mcp serve --pi-plugins-only <ACCOUNT_ID>` for each selected account and adds `--read-only` when required. The helper checks account identity and saved approvals again before each call. The private profile uses [Pi’s built-in MCP adapter](https://github.com/earendil-works/pi/blob/main/packages/coding-agent/docs/mcp.md) without shell, file tools or project extensions. Eva tested Pi 1.10.0. Tool names can contain letters A–Z or a–z, digits, underscores, dots and hyphens. Pi replaces dots and hyphens with underscores, so two names that would become identical cannot be shared together on one account.

The preview shows saved permissions and the latest tool list. Pi can omit a tool if its server starts slowly or if a parameter name prevents direct use. If a tool is missing, use **Test connection**, wait for the server to start, then try a new Chat turn. Eva leaves Pi’s code execution and tool search disabled.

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

The `plugins` setting under `[agents.<id>]` in `<EVA_HOME>/eva.toml` controls which accounts the agent may use in Eva Native, default FreeHand, OMP and Pi Chat. Each engine also needs its own sharing permission. Use the account ID shown in **Chat access** when a policy excludes an account.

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
plugins = ["abcd000000000001"]
```

In Eva Native, when an agent calls a plugin tool outside the account's allowlist, the chat pauses and shows an inline approval card. Calling `use_plugin_tool` automatically loads the plugin account if it has not been loaded yet in that turn, and remembers an approved plugin tool for the rest of the turn. On the approval card, you can click **Approve** for that step or **Allow for this chat** to let that plugin tool run without re-prompting for the rest of the current chat thread (new chats still ask). See [Safety](safety.md#allowing-a-tool-for-one-chat).

## Free web search

In **Plugins**, choose **Free web search (Exa)** under **Search**. Select the agents you want to use, choose **Save & Connect**, and review `web_search_exa` under **Tool permissions**. This optional plugin needs no API key, sign-in or local software.

To add the same plugin from a terminal and check the available tools, run

```sh
eva plugins add free-search web
eva plugins tools free-search-web
```

Eva sends each query to [Exa](https://github.com/exa-labs/exa-mcp-server) at `https://mcp.exa.ai/mcp?tools=web_search_exa`. Keep private details out of queries and treat results as untrusted web content. Exa may limit free searches. The separate `exa` plugin still supports an optional API key and a broader set of tools.

For hosted page extraction, choose **Firecrawl (no key)**. Its [free hosted service](https://github.com/firecrawl/firecrawl-mcp-server#hosted-mcp-keyless-free-tier) is rate limited and may decline anonymous requests even after a successful tool listing. URLs and searches go to Firecrawl. If access is unavailable, choose **Use Firecrawl with an API key** and open [Get an API key](https://www.firecrawl.dev/app/api-keys). Paste the key into the separate account form and choose **Save & Connect**. Requests use the selected Firecrawl account’s credits. For public searches, **Try Exa web search** opens a separate keyless service. Neither switch copies credentials or grants access.

## Browser tests for a local app

Start your app, then open **Plugins → Browser → Eva Browser Tests (built-in Rust)**.
Enter its local address, such as `http://127.0.0.1:3000`. Choose **Eva Native** and save.
The plugin needs Chrome, Chromium or Edge. It starts the browser with a new profile for
each check, so existing tabs, cookies and sign-ins stay separate. On macOS,
Eva asks Chromium to use an in-memory test keychain for that profile.

In Eva Native Chat, ask Eva to check the text on `/about` or to take a phone screenshot
of `/`. The tools accept a path on the configured app. `browser_check` reports the title,
visible text, whether expected text appeared and whether the page overflows horizontally.
`browser_screenshot` also returns a PNG. The app can run scripts and make requests, so
only connect a development server you trust. These tools use normal tool approvals.
For interactive flows, [Playwright](https://github.com/microsoft/playwright-mcp) uses an isolated browser profile. [Chrome DevTools](https://github.com/ChromeDevTools/chrome-devtools-mcp) launches a temporary profile and can inspect Chrome performance and page behavior. Install [Node.js LTS with npm](https://nodejs.org/en/download) and [stable Google Chrome](https://www.google.com/chrome/) on the computer running Eva. Verify `node --version` and `npx --version` there.

- On Linux the packaged servers use `--headless`. Install stable Chrome or a supported system Chromium package and its libraries. Eva keeps the servers’ default Chrome location at `/opt/google/chrome/chrome`. If Chrome is missing, Eva checks `/usr/bin/chromium`, then `/usr/bin/chromium-browser`. The launcher, its target and their parent directories must belong to root and allow no group or public writes. Eva never searches the project folder or `PATH` for this fallback.
- When Eva selects Chromium, the plugin setup steps show its path. Eva passes it to [Playwright](https://github.com/microsoft/playwright-mcp) with `--executable-path` and to [Chrome DevTools](https://github.com/ChromeDevTools/chrome-devtools-mcp) with `--executablePath`. If neither recognized launcher is available, install stable Chrome. Custom server settings stay unchanged.
- On macOS and Windows the packaged servers can open a browser window. Start Eva in a desktop session. On Windows, Eva checks for a native `npx.exe` or a complete Node.js installation with `node.exe`, `npx.cmd` and `node_modules/npm/bin/npx-cli.js` in the same installation.

Open **Setup steps and compatible Chat engines** for details. A tool list can load before a browser starts. Ask a compatible agent to open a page you control and report its title to verify browsing. For Chrome DevTools screenshot files, use a path under the plugin’s OS temporary directory.

The pinned browser servers omit the read-only label for navigation. In Safe mode, Pi and OMP Chat omit those navigation tools even if they are selected and shared.

## Blender

The `blender` service starts the MCP server that Blender Lab publishes ([documentation](https://www.blender.org/lab/mcp-server/), release `v1.0.3`, GPL-3.0-or-later). Use it to make and render 3D scenes, export models such as `.glb`, inspect `.blend` files, and look up the Blender Python API and the Blender manual.

Install [uv](https://docs.astral.sh/uv/getting-started/installation/) and [Git](https://git-scm.com/install/) on the computer running Eva. Verify `uvx --version` and `git --version` in a terminal there. Restart Eva if its PATH changed. Install [Blender 5.1 or newer](https://www.blender.org/download/) for scene tools. No sign-in or key is needed.

In **Plugins → Blender**, leave the program field blank for documentation tools or to use `blender` on your `PATH`. On Windows you can paste the folder containing `blender.exe` or the full path from File Explorer. On macOS paste the path to `Blender.app` or the executable inside. On Linux use the executable path, such as `/usr/bin/blender`. Eva removes surrounding quotes, resolves the executable inside a Windows install folder or Mac application and passes it to the server as `BLENDER_PATH`.

In PowerShell, quote the whole field so spaces stay in the path.

```powershell
eva plugins add blender studio --field 'blender_path=C:\Program Files\Blender Foundation\Blender 5.3'
eva plugins tools blender-studio
```

On macOS, you can use the app path.

```sh
eva plugins add blender studio --field blender_path=/Applications/Blender.app
eva plugins tools blender-studio
```

**Tool permissions** lists the tools offered by Blender Lab's server. You can load this list with Blender closed. The first launch fetches the server from projects.blender.org. If that download times out, run the following command once in a terminal to populate the uv cache. Press Ctrl+C when it starts waiting for input, then try loading the tools again.

```sh
uvx --from 'git+https://projects.blender.org/lab/blender_mcp.git@2cea8d566dde07fbac28a61d698909d69724e853#subdirectory=mcp' blender-mcp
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
| Hosted over HTTPS (`http`) | 11 | Streamable HTTP (`eva-mcp`) to the provider's endpoint, including `free-search` and `firecrawl-free`. | Network access and the service's account key if required. No local runtime needed. |
| Local program over `stdio` | 25 | Starts a local subprocess and speaks MCP over standard input/output. | 13 services use `npx` (Node.js), 7 use `uvx` (uv), 4 use `python`, and `eva-browser` uses Eva with Chrome, Chromium or Edge. |
| Not a tool server (`none`) | 1 | Used by mail triggers rather than MCP (`imap`). | An IMAP account and key. |

Before starting a `stdio` plugin, Eva checks `PATH` for the required local program and returns a clear error if it is not installed.
