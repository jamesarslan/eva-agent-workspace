# Plugins

Plugins connect Eva to services that use the Model Context Protocol (MCP). In **Plugins → Quick setup**, choose a task and check the requirements on the computer running Eva. Choose **Install & connect** for a new [local adapter](#installing-a-local-adapter) or **Save & Connect** for a hosted service or an installed adapter. New accounts start with sharing off. A successful connection lists the available tools. To check a specific page or file, share the tools you need and ask the agent to read it.

| Quick setup | What you need | First task |
|---|---|---|
| **Web search** · Exa | Internet access. No key or installation. | [Find a public page](#free-web-search) with `web_search_exa`. |
| **Browse pages** · Playwright | Node.js with npm, plus [a system browser](#browser-tests-for-a-local-app) or [a private headless browser](#installing-a-private-headless-browser). | Open a page you control and read its title. |
| **3D scenes** · Blender | uv, Git and Python 3.10 or newer (3.12+ on Windows ARM64). See [Blender](#blender) for Intel Macs and scene tools. | Inspect a saved `.blend` file. |
| **Read sites** · Firecrawl | Choose [Firecrawl Local](#firecrawl-local) on a Mac or Linux host with Rust and a C compiler, or use a [hosted reader](#free-web-search). | Read a public page as Markdown. |

Use an existing CLI sign-in to [check one GitHub repository](#github-cli-for-one-repository) or [read one Notion page](#notion-cli-for-one-page). Review who can use an account in [Chat access](#managing-plugins-in-the-web-interface). [OMP Work](#using-selected-tools-in-omp-work) also requires a connected project and an explicit choice of tools for each session.

## Installing a local adapter

The adapter is the program Eva starts to use a tool on your computer. **Install & connect** downloads it on the computer running Eva. Choose a browser separately or install Blender for scene tools. Exa and the hosted Firecrawl options need no local adapter.

| Adapter | What Eva installs |
|---|---|
| Playwright | `@playwright/mcp@0.0.86` and its locked dependencies |
| Chrome DevTools | `chrome-devtools-mcp@1.13.0` |
| Blender | Blender Lab’s `v1.0.3` source at commit `2cea8d566dde07fbac28a61d698909d69724e853` and a private Python environment |
| Firecrawl Local | [`firecrawl-local` 0.1.1](https://crates.io/crates/firecrawl-local/0.1.1) built with Cargo and the package’s locked dependencies |

The first install needs internet access. Eva runs [npm ci](https://docs.npmjs.com/cli/v11/commands/npm-ci/) with package locks and install scripts disabled for the two browser adapters. For Blender it uses [uv tool install](https://docs.astral.sh/uv/concepts/tools/) with pinned dependencies, Git and an existing Python interpreter. The installer uses a private working folder and ignores your project and user package settings.

Eva saves the adapter under `plugin-adapters` in its data folder. Accounts for the same service in that Eva home share the files and keep separate permissions. Later launches can list tools offline without npm, uv or Git. Browser adapters still need Node.js. Blender needs the installed Python interpreter. Browsing remote pages and using hosted services still require a network connection.

If installation fails, Eva leaves the new account unsaved. Check the prerequisites on the computer running Eva, restart Eva if you changed its PATH, and retry.

- **Existing account** — Open the plugin and choose **Install adapter**. Accounts and CLI commands in the same Eva home use the matching installation. Until you install one, the original `npx` or `uvx` launcher may download packages on first use.
- **Broken installation** — Choose **Repair installation → Reinstall adapter**. If Eva detects a missing file, choose **Install adapter** instead. Eva downloads a fresh copy, checks that it starts and switches only after success. It keeps one previous copy for running sessions. Reinstalling leaves all accounts and permissions unchanged.
- **Check the result** — Select **Test connection**. It lists tools without installing or repairing an Eva-managed copy.

## DeepSeek Computer Use (beta)

Open Eva directly on the Mac or Windows PC running it. Set up **Plugins → DeepSeek Computer Use** first. An action can open the named app.

### Ask a model for one action

1. In the **Eva** assistant, use **Chat** mode, **Eva Native** and a saved local or API model that supports function calls. Choose a project without sandboxing or no project.
2. Enter `/desktop ask How many windows does Calculator have?` or `/desktop ask Please bring Visual Studio Code forward.` Include the exact app name in your question.
3. **Ask model** sends the question and usual Chat context to the selected account. For this message alone, the model can propose one window count or activation. A model without tool support may only answer in text.
4. Check the proposed action, app and destination. Choose **Decline** or **Request approval**. To proceed, confirm once more in the desktop prompt. Eva returns the count or dispatch result to the same model for its answer. A dispatch means the request was sent. Check the app to verify focus.

The model can use the normal read-only Chat context. This turn excludes other plugins and job actions. The question, tool result and reply can remain in chat history. Eva saves no permission. The review expires after two minutes. **Stop waiting** closes a pending review. It cannot undo an action already approved.

Only the initiating local browser tab receives the review. Phones, messaging channels, Work and other agents cannot request desktop actions. This tool never shares screenshots or window titles, and it accepts no keystrokes or scripts.

### Keep the result local

With any agent, even without a model, enter `/desktop` to choose an app or type a shortcut.

| Type in Chat | Review |
| --- | --- |
| `/desktop count Calculator` | Count Calculator’s open windows. |
| `/desktop front Visual Studio Code` | Ask to bring Visual Studio Code forward. |

Use the exact display name without a path or extension. The action names `count_windows` and `activate` also work. Choose **Request approval** and confirm once on the desktop. Escape keeps a typed action in your draft.

The result stays in this Chat tab until you dismiss it, change chats or leave the page. **Add to draft** copies a plain-text summary into an empty message. To share it with a model, choose **Send**.

### Set up Computer Use

1. Use macOS 14 or later or an unlocked x64 Windows desktop. Install Node.js with npm (24.22.3 or later in the 24 series, or 26.13.1 or later). On Mac, **DSH Computer Use.app** may need Accessibility and Screen Recording in Privacy & Security.
2. Choose **Review installation → Install**. Allow 2 GiB free. The private copy used about 740 MiB on Mac. Eva downloads [DeepSeek Harness 0.3.0-rc.2](https://www.npmjs.com/package/@deepseek-ai/dsh/v/0.3.0-rc.2) with locked npm dependencies and install scripts disabled. Your global packages stay unchanged.
3. **Check tools** verifies the [official MCP profile](https://github.com/deepseek-ai/deepseek-harness/blob/master/packages/computer-use/cua-mcp/README.md) offline. It lists the tools and reads the API reference without opening an app.
4. Enter an exact app name such as `Calculator`. Choose **Count windows** or **Bring to front**, review the action and request approval. DeepSeek asks for broad control of that app and may launch it. Deny unexpected prompts on the desktop.

Each request starts a fresh profile and closes it afterward. Eva returns only a count or dispatch result. **Setup and permissions** lets you repair or remove the private copy. Manage system permissions separately.

## Listing accounts and the catalogue

List the plugin accounts you have already added:

```sh
eva plugins
```

(`eva plugins list` prints the same list.)

Browse the 40 services in the built-in catalogue or filter them by keyword.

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

## GitHub CLI for one repository

Use **GitHub CLI (read only)** to check repository updates with your existing GitHub.com sign-in. The account stays tied to one username and one repository. Eva never asks for a token here.

1. On the computer running Eva, install the [official GitHub CLI](https://cli.github.com/) if needed. Run [`gh auth status --active --hostname github.com`](https://cli.github.com/manual/gh_auth_status) to check which login is active. If needed, sign in with [`gh auth login --hostname github.com`](https://cli.github.com/manual/gh_auth_login).
2. In **Plugins**, find **GitHub CLI (read only)** and add an account. Choose **Check GitHub sign-in** to fill an empty username field. This check can contact GitHub and returns only the active username.
3. Confirm the username and enter the exact `owner/repository`, including capitalization. Leave out the URL and `.git`. Select **Save & Connect** to verify access. The three tools start unshared.
4. In [Choose Chat tools](#choose-chat-tools), select the reads you need and save. For example, share `github_recent_commits` with OMP and ask “What changed recently on the default branch?”

| Tool | What it returns |
|---|---|
| `github_repository_summary` | Visibility, archived status, default branch and last push time |
| `github_recent_releases` | Published entries among the five most recently created releases, including any prereleases |
| `github_recent_commits` | Up to five default branch commit subjects, short IDs and dates |

These tools accept no arguments and cannot write, read files or list other repositories. Repository names, tags and commit subjects can reach the model you choose. Treat them as untrusted text.

Eva starts `gh` with its [default profile](https://cli.github.com/manual/gh_help_environment) and leaves out token variables and custom configuration paths. Each read checks the active sign-in and uses a fixed [GitHub API query](https://cli.github.com/manual/gh_api) to verify the username and exact repository together. A changed login, missing access or a renamed repository stops the read. Check the sign-in and choose **Test connection** to retry. To change the saved login or repository, add a separate account and review its permissions.

## Notion CLI for one page

**Notion CLI (read only)** uses the [official Notion CLI beta](https://www.notion.com/help/use-notion-from-your-terminal-with-notion-cli) installed on the computer running Eva. A full workspace member can use it with an existing sign-in. Guests and restricted members cannot sign in to this CLI.

1. Follow [Notion’s installation instructions](https://developers.notion.com/cli/get-started/installation) for macOS, Linux or Windows x64. Check `ntn --version` and restart Eva so it can find the program.
2. In a terminal on that computer, run [`ntn login`](https://developers.notion.com/cli/get-started/authentication). On a computer without a browser, use `ntn login --no-browser` and complete Notion’s prompts. Check the code in your own browser and terminal. Keep sign-in links and codes out of Eva. This reader needs a working system keychain, including on a headless server.
3. In **Plugins**, add **Notion CLI (read only)**. Check the sign-in with **Workspace ID** blank to use the default workspace. For another signed-in workspace, enter its ID first. Confirm the returned workspace and connection. The [connection ID](https://developers.notion.com/reference/get-self) can identify a Notion bot.
4. Enter the **Page ID** from the end of the page link, before the question mark. It has 32 hexadecimal digits, with or without hyphens. Choose **Save & Connect**, then [share the tools](#choose-chat-tools) you need.

`notion_page_summary` reads the title and last edit time. `notion_page_excerpt` returns up to 240 characters per text block from the first ten top-level blocks. It skips linked text, mentions, files and child pages. It never follows links or searches the workspace. Page text can reach your chosen model. Treat it as untrusted.

Eva asks the CLI to use the saved workspace for each [API request](https://developers.notion.com/cli/guides/api-requests). It checks the workspace and connection IDs before and after each read. If Notion omits a required ID or the sign-in changes, the read stops. To select a different workspace, connection or page, add another account. The separate **Notion** plugin uses an internal integration secret and has its own permissions.

## Slack for invited channels

Open **Plugins → Slack**. The computer running Eva needs Node.js and npx for the [community Slack adapter](https://github.com/korotovsky/slack-mcp-server/tree/v1.3.0).

1. Open the app template in Plugins. Choose a workspace in Slack, review the [app manifest](https://docs.slack.dev/app-manifests/configuring-apps-with-app-manifests/) and install the app. Workspace rules may require an administrator’s approval or prevent creating apps.
2. In Slack’s **OAuth & Permissions**, copy the **Bot User OAuth Token** into the account form in Eva. Keep **Read-only** on. Save and test the connection.
3. Invite the bot to a channel in Slack. Share only the tools your agent needs. Ask it to list the bot’s channels with `channels_me`, then use a channel ID to read messages with `conversations_history` or thread replies with `conversations_replies`.

The template requests channel metadata, [history in channels the bot has joined](https://docs.slack.dev/reference/methods/conversations.history/) and user details to identify message authors. It requests no direct messages or posting. Read-only mode starts only those three tools and skips the startup directory cache. Prefer channel IDs because a name lookup can trigger a directory refresh.

Posting requires a separate permission change in Slack, reinstalling the app and turning off read-only mode in Eva. Review the additional tools before sharing. Leave read-only on for the template above.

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

`<ACCOUNT>` in `tools`, `allow`, `disallow`, `enable`, `disable`, and `test` accepts the saved account name, label, service ID, or account ID. Use the ID when a name could refer to more than one account.

## Testing accounts and enabling per coding agent

Check a saved account’s required settings, credentials and local launcher. This check is local. Use `eva plugins tools work` to contact the server and list its tools.

```sh
eva plugins test work
```

Switch a saved plugin account on or off for a specific coding agent (`freehand`, `claude`, `codex`, `omp`, `pi`, `opencode`, `hermes`):

```sh
eva plugins enable work freehand
eva plugins disable work freehand
```

## Managing plugins in the web interface

If you see **Preview only**, use an **Example name** and choose **Add example**. You can try sharing and permissions without signing in or contacting any service. The examples stay in the preview server’s memory. Use the installed app to connect a real account.

Open **Plugins**. **Everyday apps** groups Slack, Google Workspace (Gmail), Microsoft 365, Notion and GitHub. Choose **Connect** for setup, or search for another service. Install any dependencies on the computer running Eva. Follow the links beside a missing program and choose **Check again**. If the program still isn’t detected after a change to `PATH`, restart Eva.

Enter an account name and any required settings. Web accounts start with sharing off. Expand **Sharing** to change the defaults. You can connect and inspect the tools before enabling an engine. Earlier accounts keep their existing switches. Routines and terminal commands select their accounts separately.

Under **Chat access**, choose an agent and engine to preview which saved accounts its policy allows. Changing this preview leaves permissions alone. **Review** opens one account and requests its current tool list. Search by service, account or tool name. Saved permissions and the latest connection check appear separately. Check engine installation and sign-in under **Models → Agents**.

| Chat engine | How to share an account |
|---|---|
| Eva Native | Turn on **Eva Native**. The agent can request tools on the account and asks for approval when required. |
| Default FreeHand Chat | **FreeHand** shares the entire server through ACP, subject to agent policy. FreeHand can call its tools without asking. Saved CLI profiles and the text fallback receive no direct plugin links. |
| OMP Chat | Select the **OMP** column in **Choose Chat tools**. See the steps below. |
| Native Pi Chat | Select the **Pi** column in **Choose Chat tools** and use an API connection. Pi starts with no tools. |
| Codex or Claude Code | Choose the tools for that engine. In the Chat composer, open **Plugins** and select the account for this conversation. Claude asks before each call. |
| Antigravity and Classic | Eva does not attach catalogue accounts to these chats. |

Enabled custom MCP servers follow agent policy in Eva Native and default FreeHand Chat. OMP, Pi, Codex and Claude Chat sharing and the [OMP Work picker](#using-selected-tools-in-omp-work) cover catalogue accounts only.

[FreeHand ACP](https://github.com/microsoft/FreeHand/blob/main/docs/acp.md#trust-and-permissions) runs commands through its shell. Eva’s per-tool approval checkboxes do not limit FreeHand. Only share servers you trust as a whole. Eva withholds catalogue accounts and custom servers from FreeHand in Safe or Plan mode, sandboxed projects, and read-only or draft agents. The core Eva connection remains available for questions and checklists. Settings and servers in FreeHand’s own profile are separate. On Windows, run Eva and FreeHand together in WSL.

The **read-only mode** switch appears when the service supports it. For example, Google Workspace can hide tools that make changes. Playwright has no such switch. Tool approvals are a separate choice. Eva asks by default, and you can explicitly let it run all tools that the plugin labels read-only. Those labels come from the plugin and can be wrong.

Once the account is saved, Eva loads its tools. If the list fails to load, check the instructions for that plugin and select **Retry loading tools**. **Test connection** checks the adapter without changing those permissions. For Google Workspace and Microsoft 365, **Check tools** can list tools before you sign in. **Sign-in unverified** means the provider may ask you to sign in on first use. Listing tools never proves that an account can read a document or send a message. The same applies to custom HTTP connectors with OAuth.

### Choose Chat tools

Open the account or choose **Review** in **Chat access**. After its list loads, select **Choose Chat tools**. Some accounts offer a shortcut such as **Show tools to open and read a page**. This filters the list without selecting anything. Choose **Show all tools** to see the rest.

- **Allow** gives Eva permission to call that tool without an account prompt. Agents can have stricter rules.
- Select each engine that should have the tool. A check in **OMP**, **Pi**, **Codex** or **Claude** selects **Allow** too. Clearing **Allow** removes all four choices. On a narrow screen, switch between the two pairs of columns.
- Search for a tool by name. Open its row to see the exact name and description. Each column has a menu to add read-only tools, add all shown tools or clear the shown selection. Adding read-only tools keeps existing selections, including writes.
- Review the counts and select **Save changes**. The account and all Chat selections save together. If another window changed the choices, reopen the review. Unlisted tools keep their existing permissions. Tools added later start off.

To read a repository file in OMP, use the separate hosted **GitHub** plugin with a fine-grained token that has read access to Contents for that repository. Look for `get_file_contents` and select **OMP** on that row. Save, check the selected agent in **Chat access**, then ask OMP Chat to read the README.

### Limit tools for a conversation

Choose **Tools** in Eva Native or **Plugins** in another agent beside your message. Choosing fewer accounts here only changes this conversation. It cannot grant a tool that is off for the account or agent. After changing an agent, an account or a folder, check the selection again.

In **Eva Native**, search for plugins, enabled MCP servers and skills. Select the items to keep, then choose **Use in chat**. The **Tools** button shows the number selected. **Turn all off** clears these optional items. Choose **Use saved permissions** to include newly available items again. Built-in tools and earlier messages stay available.

Skills come from the agent’s starter kits and the folders in `[connectors].skills_dirs`. Each folder can contain a `SKILL.md` itself or one skill per immediate subfolder. The model sees names and short descriptions and can read each selected skill on demand.

**Eva Native, OMP and Pi** use their saved Chat permissions by default. Linking an account to a project for Work does not limit those Chat permissions to that folder. If an account should stay out of other chats, turn sharing off for that engine. OMP and Pi can use catalogue accounts only.

**Codex and Claude** start with no Eva accounts. Once you share tools in Plugins, select the account again in the conversation. A project link limits these agents to the linked folders. Expanding that set of folders turns their tool choices off until you review them. Moving a chat preserves the messages but clears the selection. Plan mode and sandboxed projects do not support this option. [Read about approvals and supported tools](agent-sign-ins.md#use-eva-plugins-in-codex-and-claude-chat).

### Individual permissions

Expand **Individual permissions** for separate controls, including **Stop sharing** for each engine. If the tool list is unavailable, you can still stop sharing saved tools.

For a long list, choose **Select all** to include every tool currently shown for that
account, including tools that can change or delete data. Review the selection and press
**Save**. Those tools can run without asking, subject to the agent's other permissions.
This leaves engine choices unchanged and does not add tools to OMP, Pi, Claude or Codex Chat. In **Chat access**,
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

Eva starts a separate `eva mcp serve --plugins-only <ACCOUNT_ID>` process for each selected account and adds `--read-only` when needed. Install matching `eva` and `eva-d` binaries together. The helper lists only shared names still approved for that account and checks for changes before each call. OMP Chat runs with built-in tools disabled on every account. For local file edits, choose [Work](work.md) and review the project and trust mode.

### Using selected tools in OMP Work

Each new [Work session](work.md) starts with no plugin tools selected. Install matching `eva` and `eva-d` binaries together on the host. Choose a saved project and either a ready OMP model or a shared API or local model account.

1. In **Plugins**, open the account. Choose **Projects → Connect…** next to the saved folder. Check the path and choose **Connect project**. Project engines already enabled for this account can now use it there. Connecting a folder leaves the engine switches and Chat tools unchanged.
2. Turn on **OMP project**. In **Choose Chat tools**, select the tools in the **OMP** column and choose **Save changes**. This also shares them with OMP Chat, where they can run without asking.
3. In **Work → Start session**, choose that project and **OMP**. With **Agent default**, choose a preset or a specific model. With a shared account, use the **Default** preset. Leave **Advisor** and the separate worktree off. Open **Choose plugin tools** and select up to 24 tools across four accounts. Changing launch settings can clear the selection.
4. Review the first request for each tool in Work. Results go to the selected model. A session approval for an eligible repeated read still requires the account, project and tool permissions to match on every call.

Choosing tools pins the primary model for the session. With OMP’s own sign-in, its built-in tools are limited to read, write and edit. To change the model, start a new session and review access again.

To reuse the selection, choose **Save for folder**. Next time, open **Choose plugin tools** and choose **Use saved list**. Eva rechecks access and leaves the list unavailable if a tool has been revoked. **Forget list** clears the saved choices without changing project permissions.

For example, select Playwright’s `browser_navigate` and `browser_snapshot` to read a test page. Safe mode requires a read-only label and blocks navigation. Plan mode and sandboxed projects do not support these tools. If a folder is missing, restore the folder before connecting. For a disabled project, switch it back on in Projects first.

To revoke access for one folder, choose **Projects → Disconnect** on that account. Other folders and Chat permissions stay unchanged. If permissions change during a Work session, review them and start a new session. To revoke OMP Chat sharing as well, choose **Stop sharing** under **OMP Chat**.

### Sharing tools with native Pi Chat

1. Install [Pi](https://pi.dev/) on the computer running Eva. In Chat, choose **Pi** and a shared API or local model connection. A saved Pi sign-in supports conversation only, without plugins. For an API connection Eva uses a fresh, private Pi profile for each turn and leaves your regular Pi settings alone.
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

In **Plugins → Quick setup**, choose **Web search**. In the catalogue it’s called **Free web search (Exa)**. Choose **Save & Connect** and review `web_search_exa` under **Choose Chat tools**. This optional plugin needs no API key, sign-in or local software.

To add the same plugin from a terminal and check the available tools, run

```sh
eva plugins add free-search web
eva plugins tools free-search-web
```

Eva sends each query to [Exa](https://github.com/exa-labs/exa-mcp-server) at `https://mcp.exa.ai/mcp?tools=web_search_exa`. Keep private details out of queries and treat results as untrusted web content. Exa may limit free searches. The separate `exa` plugin still supports an optional API key and a broader set of tools.

For hosted page extraction, choose **Firecrawl (no key)**. Its [free hosted service](https://github.com/firecrawl/firecrawl-mcp-server#hosted-mcp-keyless-free-tier) is rate limited and may decline anonymous requests even after a successful tool listing. URLs and searches go to Firecrawl. If access is unavailable, choose **Use Firecrawl with an API key** and open [Get an API key](https://www.firecrawl.dev/app/api-keys). Paste the key into the separate account form and choose **Save & Connect**. Requests use the selected Firecrawl account’s credits. For public searches, **Try Exa web search** opens a separate keyless service. Neither switch copies credentials or grants access.

## Firecrawl Local

Use [Firecrawl Local](https://docs.firecrawl.dev/quickstarts/firecrawl-local) when you have a public page URL and want the Eva host to fetch it directly. It needs no API key, Firecrawl account, Docker or browser. For search, use [Exa](#free-web-search). If you already run a Firecrawl v2 server, you can [connect it directly](web-reading.md#connecting-a-page-reading-service).

1. On a Mac or Linux computer running Eva (ARM64 or x86-64), install [Rust with Cargo](https://rustup.rs/) and a C compiler. Use Xcode Command Line Tools on macOS or your distribution’s C build tools on Linux. Check `rustc --version` (1.89 or newer), `cargo --version` and `cc --version`. Restart Eva after changing its PATH. On a native Windows host, choose a hosted reader instead.
2. In **Plugins**, open **Firecrawl Local** and choose **Install & connect**. Allow several minutes and a few gigabytes of free disk space. Eva uses [Cargo](https://doc.rust-lang.org/cargo/commands/cargo-install.html) to build the pinned package from crates.io inside its own data folder. It checks the version and clears the build files. Testing or using the reader never downloads a package.
3. Under **Choose Chat tools**, share `firecrawl_read_page` with the agent you want to use. Ask it to summarize a public documentation page and include the URL.

The tool accepts one HTTP or HTTPS URL with a public domain and the standard port. Avoid private links, credentials and signed URLs. The website sees the request from the Eva host. Firecrawl checks public addresses on redirects. Eva disables Firecrawl Cloud and browser rendering, uses a fresh temporary profile and returns up to 16,000 characters of Markdown to the selected model. Treat page content as untrusted. Pages requiring JavaScript or sign-in may be incomplete or unavailable.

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

For interactive flows, [Playwright](https://github.com/microsoft/playwright-mcp) uses an isolated browser profile. [Chrome DevTools](https://github.com/ChromeDevTools/chrome-devtools-mcp) launches a temporary profile and can inspect Chrome performance and page behavior. Install [Node.js LTS with npm](https://nodejs.org/en/download) on the computer running Eva. Verify `node --version` and `npm --version` there. Choose the [private headless browser](#installing-a-private-headless-browser) or use a system browser.

- On Linux the packaged servers use `--headless`. Install stable Chrome or a supported system Chromium package and its libraries. Eva keeps the servers’ default Chrome location at `/opt/google/chrome/chrome`. If Chrome is missing, Eva checks `/usr/bin/chromium`, then `/usr/bin/chromium-browser`. The launcher, its target and their parent directories must belong to root and allow no group or public writes. Eva never searches the project folder or `PATH` for this fallback.
- When Eva selects system Chromium, the plugin setup steps show its path. Eva passes it to [Playwright](https://github.com/microsoft/playwright-mcp) with `--executable-path` and to [Chrome DevTools](https://github.com/ChromeDevTools/chrome-devtools-mcp) with `--executablePath`. If neither recognized launcher is available, install [stable Google Chrome](https://www.google.com/chrome/) or choose the headless option. Custom server settings stay unchanged.
- On macOS and Windows the packaged servers can open a browser window. Start Eva in a desktop session. On Windows the installer uses `node.exe` with `node_modules/npm/bin/npm-cli.js` from the same installation, or a native `npm.exe`. The original launcher checks for a native `npx.exe` or the matching `node.exe`, `npx.cmd` and `node_modules/npm/bin/npx-cli.js`.

Open **Setup steps and compatible Chat engines** for details. A tool list can load before a browser starts. Ask a compatible agent to open a page you control and report its title to verify browsing. For Chrome DevTools screenshot files, use a path under the plugin’s OS temporary directory.

The pinned browser servers omit the read-only label for navigation. In Safe mode, Pi and OMP Chat omit those navigation tools even if they are selected and shared.

### Installing a private headless browser

For trusted development pages, Eva can install **Chrome Headless Shell** on the host. It opens no windows and uses a separate temporary browser profile. It does not update automatically. Use an up-to-date system browser for everyday browsing. The separate **Eva Browser Tests** plugin still requires a system browser.

1. In **Plugins**, open **Playwright** or **Chrome DevTools**. Choose **Install & connect** for a new account or **Install adapter** for an existing account.
2. Expand the browser choice on that account. Choose **Install headless browser**. If another account already installed it, choose **Use headless browser**. Files are shared within the same Eva home. Each account keeps its own choice and permissions.
3. Share only the tools you need. To check a local app, try `browser_navigate` and `browser_snapshot` for Playwright or `new_page` and `take_snapshot` for Chrome DevTools. Ask your agent to open the URL and read a heading. A detected browser or a successful tool listing alone cannot verify a page load.

Eva uses [Playwright’s browser installer](https://playwright.dev/docs/browsers#chromium-headless-shell) to fetch [Chrome Headless Shell 159.0.8154.6](https://googlechromelabs.github.io/chrome-for-testing/159.0.8154.6.json). Allow five minutes, about 130 MB of network traffic and up to 301 MB installed, plus temporary space. The installer uses a private directory, checks the downloaded files against pinned SHA-256 checksums and opens a built-in test page before selecting the browser. It keeps the browser’s notices and discards temporary tools including FFmpeg. It does not install system dependencies.

The packages cover Windows x64, macOS on Intel or Apple Silicon and Linux with glibc on x86-64 or ARM64. Check [Playwright’s current system requirements](https://playwright.dev/docs/intro#system-requirements). Linux needs the normal browser libraries and a working sandbox. Eva tested macOS on Apple Silicon and Fedora 44 on x86-64. The other platforms have matching release files but were not run in those checks.

If a selected browser is missing or damaged, Eva stops using that account for browsing. **Reinstall headless browser** replaces the shared files after a successful check and keeps one previous copy for running sessions. Choose the system browser to switch this account back. Start a new connection to use a changed selection.

## Blender

The `blender` service starts the MCP server that Blender Lab publishes ([documentation](https://www.blender.org/lab/mcp-server/), release `v1.0.3`, GPL-3.0-or-later). Use it to make and render 3D scenes, export models such as `.glb`, inspect `.blend` files, and look up the Blender Python API and the Blender manual.

Install [uv](https://docs.astral.sh/uv/getting-started/installation/), [Git](https://git-scm.com/install/) and [Python 3.10 or newer](https://www.python.org/downloads/) on the computer running Eva. On Windows ARM64 use Python 3.12 or newer. Verify `uv --version`, `git --version` and `python3 --version` (or `python --version` on Windows). Restart Eva if its PATH changed. Install [Blender 5.1 or newer](https://www.blender.org/download/) for scene tools. No sign-in or key is needed.

On an Intel Mac, choose **Save & Connect**. Eva uses the original `uvx` command for Blender on this platform because a pinned dependency lacks a compatible prebuilt package. The first launch may download packages into the uv cache.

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

After connecting, select **Choose Chat tools**. You can list the tools with Blender closed. For a saved file, choose **Show tools to inspect a saved scene** to find `get_blendfile_summary_datablocks_for_cli`. The installation needs access to projects.blender.org and PyPI.

For an older account using `uvx`, this command can warm the uv cache. Press Ctrl+C when it starts waiting for input, then try loading the tools again. The cache is separate from the [adapter installed by Eva](#installing-a-local-adapter).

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
| Local program over `stdio` | 28 | Starts a local subprocess and speaks MCP over standard input/output. | The catalogue defaults are 13 `npx` launchers, 6 `uvx`, 4 `python` and 5 Eva commands for `eva-browser`, `github-cli`, `notion-cli`, `neptune-memory` and `firecrawl-local`. Check the service requirements and the four [installable adapters](#installing-a-local-adapter). |
| Not a tool server (`none`) | 1 | Used by mail triggers rather than MCP (`imap`). | An IMAP account and key. |

Before starting a `stdio` plugin, Eva checks `PATH` for the required local program and returns a clear error if it is not installed.
