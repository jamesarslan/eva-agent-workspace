# Plugins

Open **Connectors** to search apps and accounts. **Browse** has mail, Slack and the app catalogue. **Saved** lists your connections. Filter the list to find accounts that need attention, are switched off, have never been tested or are shared with a program or project. Open one to check it, change permissions or remove it. **MCP servers** shows saved MCP connections and separate custom servers. **Starter kits** groups apps by task.

For mail and Slack, **Use in Eva Native** starts checked on supported hosts. Leave it on to give Eva the reader after verification. Clear it to save the account without sharing it. You can change this later in **Saved**. Existing connections keep their permissions.

### Full app access

To start with **Full app access** checked for new, eligible apps, set `new_app_full_access = true` in the existing `[server]` section of the host's `eva.toml` and restart Eva. This option is off on a new installation. Only enable it for apps you trust. It allows eligible agents to use the app's read, change and sensitive tool groups, including actions that can send or delete data. Clear the box before connecting to use the usual approval settings.

Agents with a list of allowed apps keep that list. A provider's own scopes, read-only adapters, tool checks and project permissions still apply. The setting does not change saved connections, your personal browser or dedicated mail and Slack readers. To change one saved connection, open **Saved** and select the app.

### Quick setup

Choose **Install & connect** for a new [local adapter](#installing-a-local-adapter) or **Save & Connect** for a hosted service or an installed adapter. See [What an app may do](#what-an-app-may-do).

| Quick setup | What you need | First task |
|---|---|---|
| **Web search** · Exa | Internet access. No key or installation. | [Find a public page](#free-web-search) with `web_search_exa`. |
| **Browse pages** · Playwright | Node.js with npm, plus [a system browser](#browser-tests-for-a-local-app) or [a private headless browser](#installing-a-private-headless-browser). | Open a page you control and read its title. |
| **3D scenes** · Blender | uv, Git and Python 3.10 or newer (3.12+ on Windows ARM64). See [Blender](#blender) for Intel Macs and scene tools. | Inspect a saved `.blend` file. |
| **Read sites** · Firecrawl | Choose [Firecrawl Local](#firecrawl-local) on a Mac or Linux host with Rust and a C compiler, or use a [hosted reader](#free-web-search). | Read a public page as Markdown. |

Use an existing CLI sign-in to [check one GitHub repository](#github-cli-for-one-repository) or [read one Notion page](#notion-cli-for-one-page). Each app has [a page](#the-page-of-an-app) where you choose who may use it and what it may do. [OMP Work](#using-selected-tools-in-omp-work) also requires a connected project and an explicit choice of tools for each session.

## Connect an app or server in one step

The box under **Tools → Your apps**, and on top of **Plugins**, takes what you have:

- the address of a server, such as `https://example.com/mcp`
- a command, such as `npx -y demo-server`, `uvx demo-server` or `docker run -i --rm demo/server`
- the JSON or TOML block from a README, as Claude, Cursor, VS Code or Codex use it
- a name from Eva's catalogue, such as `Linear`

Press **Continue**. Eva shows what it understood: the address it will contact, or the whole command it will start. Nothing starts yet. Fill in what is missing. A key goes into a private field and then into the [key store](#listing-accounts-and-the-catalogue), never into a settings file. If the pasted text holds a key, Eva uses it when you connect and does not show it again.

Press **Connect**. Eva contacts or starts the server and lists its tools. If the server does not answer, Eva says why and saves nothing. If it refuses the key from your text, the card has a field for another one. Brave Search and Tavily list their tools with any key, so for these two Eva also makes one small search to find out whether the key works. It does the same when you press **Test** or save a new key.

The app is ready for agents allowed to use it. It works from the next message in Eva Native, in Chat, Work and `eva run`. The card shows access. **Done** closes it. These are the usual permissions without [Full app access](#full-app-access).

- An app of Eva's catalogue **reads alone and asks before changes**. Databases, cloud accounts and Slack also start for looking only: Eva starts their server so that it offers no tools that change something. The page of the app has the button **Let it make changes**.
- A server you pasted **asks before each step**, because Eva does not know it. When some of its tools only look, one button lets those run: **Let the 2 tools that only look run**.

**Change** on the card opens the rest: choose who may use it, or open the page of the app.

**Sign in with the browser.** Many hosted servers want to know who you are. When such a server offers a browser sign-in that Eva can use, press **Sign in with the browser**, then **Open the sign-in page**. You sign in on the page of the app, and Eva does not see your password. Open that page in a browser on the computer running Eva, because the answer goes to that computer. The page is good for about ten minutes. Eva says when nobody signed in or when the app refused, and **Start again** makes a fresh link. Eva keeps the sign-in in the key store and renews it. If it ends, **Test** on the app's row offers **Sign in again**, and your choices stay. For every other server, choose **Use a key instead** and paste a key from the settings page of the app.

These apps of Eva's catalogue offer the sign-in first: Linear, Notion, Jira and Confluence, Stripe, Cloudflare, Hugging Face and Vapi. Type the name, or choose **Connect** next to the app in **Plugins**. Eva then uses the server that the maker hosts, and installs nothing. **Use a key instead** opens the form for a key. With a key, Notion, Jira and Confluence run as a program on the computer running Eva. What a signed-in app may do depends on what you allow there and on [its page in Eva](#what-an-app-may-do). Looking only works only with a key.

**From a chat.** Write "connect Linear", or paste an address or a JSON block. Eva Native puts the same box under its reply, in Chat and in a [Work session](work.md#apps-in-an-eva-native-session). A key you wrote in the message is hidden there and already in the box: **The key from your message**. Press **Connect** to use it for this app, or **Use another key** if it belongs to something else. All of Eva's agents can use the app from the next message on. After a restart of Eva the box asks for the key again.

Later the box says who may use the app, and **Change who** changes it. If nobody may use it, the box says so and offers **Turn on for all agents**. "Turn Brave off again" in Chat turns the app off for everyone and keeps its key. Turning it on again is your click: ask for it, and the box has the button.

**When an app refuses its key.** The step says, for example, "Brave Search refused the key", and **Change the key** stands under the reply. Type the new key there, then send your request again. Who may use the app stays as it was. When an app answers 403 without saying why, Eva says that it did not allow this: the key may be wrong, or it may not cover what you asked for.

**From a terminal.** [`eva mcp add`](commands.md#eva-mcp) understands the same text.

### Servers you already use in other programs

Open **Found on this computer** under the box. Eva reads the servers you set up in Claude Code, Claude, Codex, Cursor, VS Code, OMP, Hermes, goose, Gemini CLI, opencode, Windsurf and Zed on the computer running Eva. It reads names, commands and addresses, and it changes nothing in the other program. **Use in Eva too** connects one. Eva drops keys while it reads and asks you for them again.

### Review a saved MCP server

Open **Connectors → MCP servers**. Choose a saved connection to see its tool rules, project limits and access for other programs. For a new connection with a sign-in, a key or per-tool rules, use **Add custom MCP**.

The separate **Custom MCP servers** list accepts a direct command or address. Only add servers you trust as a whole. A space separates arguments. To keep an argument with spaces or an empty argument, enter a JSON list such as `["--folder", "Demo folder", ""]`. Keep secrets out of the command, arguments and address.

- **Test connection** asks once before listing tools. A local command starts in a temporary folder with a limited environment. It can still read files and use the network as your user.
- **Edit** keeps the ID. Saving disables the server and clears approval for the terminal. If a command received environment variables, review their names before deciding whether the new command should receive them. A change in another tab requires a fresh review.
- **Enable** lets eligible agents use the server. For a local command, **Review for CLI → Approve for CLI** also lets Eva’s terminal tools run it while enabled. **Revoke CLI approval** leaves the daemon’s switch alone. A connection test never grants terminal access.

### Your apps

Eva Native already uses enabled MCP servers and connected apps when the agent’s settings allow them.
For apps already on in another engine, **Tools → Your apps → Enable for Eva Native** adds the listed
connections in one step. On the computer running Eva you can use `eva plugins enable-native`.
The command checks the current connections once. It installs nothing and starts no server.

Paused apps, connections shared with nobody or limited to certain agents or one chat, and
**My Chrome** keep their own settings. Tool rules, agent limits and access for outside programs
stay in place. Adding a connection does not grant permission to run its tools without asking.

Each connected app has a row with its state and who uses it. The name opens [the page of the app](#the-page-of-an-app).

- The switch turns the app off for everyone. Your choices stay for when you turn it on again.
- When something is wrong, the row says what in plain words and offers the one step that helps, such as **Change the key** or **Sign in again**. After a failed test it keeps the reason in one line, such as what the program of the app said before it stopped. Eva removes keys and the names of your folders from it.
- **On for nobody** means that no agent can use the app. **Turn on for all agents** changes that.

Opening **Plugins** starts no app and contacts nobody. The rows and pages show what Eva saw the last time. Eva renews the list of tools when an agent uses the app, and when you press **Test**.

## Native tool calls

After connecting a server, try `eva run "List the tools available from my connected apps. Do not change anything."` Use `eva plugins list` to find a saved account. To use one account for a run, pass `--plugin ACCOUNT`. A separately registered custom server uses `--plugin custom:ID`. The server must be enabled and shared with Eva. A local command must already be approved.

In a terminal chat or `eva run`, helpers share the main agent’s MCP connections. Helpers can look up information under the same approval rules. The main agent handles changes, sends and browser work. If an app is missing, check that it is enabled and shared with Eva before opening a new chat.

When a call fails, open the step in Work to see the saved input and output. Eva checks the types and required fields it understands before calling the server. It can correct an unambiguous spelling like `itemId` for `item_id` on a strict read tool. A tool hint cannot grant permission. A structured reply is visible even if the server supplies no text.

If a service times out, try a smaller read. Eva pauses identical requests for 30 seconds. A rate limit pauses that tool for one minute. A missing scope or unavailable method pauses it for five minutes on that connection in the session. Check delivery before repeating any send.

## What an app may do

Eva puts each tool of an app into one of three groups:

| Group | What it holds | A new app of the catalogue | A server you pasted |
|---|---|---|---|
| **Reads** | Lists, searches, opens and downloads | Allow | Ask |
| **Changes** | Creates, edits, moves, comments | Ask | Ask |
| **Deletes, sends or pays** | Deletes, sends messages, publishes, spends money, runs any code | Ask | Ask |

Each group has the same three choices, and so has each tool:

- **Allow** — it runs without a question.
- **Ask** — it follows the [mode](safety.md) of the chat or session, which usually means a question. A routine has nobody to ask, so it leaves these tools out.
- **Off** — agents do not see the tool and cannot call it. This holds in every mode, also in **Allow everything**.

Eva reads the name and the description of a tool, what the app says about it, and which values it takes. When these disagree, the more careful group wins. A tool that Eva cannot place stands under **Changes**. Three things ask even when their row is on **Allow**:

- **A new tool, or one that changed.** The row and the tool have a mark, **New** or **Changed**. The mark goes away once you open the row and look.
- **A tool under Changes that the app itself calls destructive.** Set that one tool to **Allow** if you want it to run alone.
- **A tool that gives no sign whether it changes something.** Set that one tool to **Allow** if you know it.

A comment stands under **Changes**. Its row says that others can see what it writes.

The same rules count in Chat, Work, routines, `eva run`, for other programs and in the terminal.

### The question in a chat

When a tool is on **Ask**, the chat pauses with a card. It names the app, says what will happen, and shows the values that matter, such as the title of an issue. **Details** has everything that will be sent. In Chat and in Work the answers are the same:

- **Allow once** — this one call.
- **Allow reads in this chat** or **Allow reads in this session** — the listed reads on this account. The built-in Slack connection can group channel lists, history and replies. Other eligible tools cover only the named method, even if another tool has a similar name.
- **Allow for this session** — this tool, in this chat or session, until it changes.
- **Always allow this tool** — sets this tool to **Allow** on the page of the app.
- **Deny** — the agent goes on without it.

Where the step allows it, the card also offers [**Allow everything for this session**](safety.md#allowing-everything-for-one-session). That is about the whole session and not about this app.

A tool that deletes, sends or pays has only **Allow once** and **Deny**.

Read approvals leave your saved rules alone. A different account, a changed tool or an unrecognised request needs a fresh check. In Chat, changing the project, mode or safety level ends the approval. In Work it ends with the session. See [how to ask again](why-she-asks.md#let-eva-repeat-a-read).

### The page of an app

Open it from its row in **Plugins**. It has the name, how the app is doing, a switch for on and off, **Who may use it**, and the three rows. Each press saves at once, and **Undo** takes it back. Press the name of a row to see its single tools with the same three words. A tool without a choice of its own follows its row.

**Who may use it** has three choices: all agents, only some agents, or only one chat. A choice of some agents or one chat also ends sharing with projects and other programs. In the terminal, `eva plugins who <ACCOUNT>` shows the choice, and names of agents after it or `--all` change it.

Everything else is in the menu with the three dots:

- **Test** — asks the app for its tools now.
- **Change key or settings**, or **Sign in again** for an app with a browser sign-in.
- **Connect another account** — a second account of the same service, with its own choices.
- **Projects** — folders where the coding agents may use the app.
- **Other programs** — see [below](#other-programs).
- **In the terminal** — the commands for the same choices.
- **Remove** — asks first, then deletes the account and its key.

![The page of a connected demo app](images/plugins.png)

### Other programs

A chat can also be answered by Claude Code, Codex, OMP or Pi. Turn a program on under **Other programs**, and it can use the tools of this app that run without a question, also ones you allow later. Eva checks this again before each call. These programs cannot show Eva's question card, so tools on **Ask** stay away from them. In a chat, choose the app under **Apps** behind **+**. [More on Codex and Claude](more-coding-agents.md#use-eva-plugins-in-codex-and-claude-chat).

Under **Direct connections**, choose which programs can start the app themselves. A direct connection can give the program more tools than in Chat. Eva cannot ask there or leave out single tools. When a service can start for looking only, Eva starts it that way for them until all three rows are on **Allow**. The page says which case it is.

A program outside Eva that uses [`eva mcp serve`](commands.md#eva-mcp) can call the tools on **Allow** and no others.

### Accounts from before

Choices from an older Eva are read once and carried over. A tool that ran without a question still does, and a tool that asked still asks. No account can do more than before. Where an older choice has no match, the tool asks.

## Installing a local adapter

The adapter is the program Eva starts to use a tool on your computer. **Install & connect** downloads it on the computer running Eva. Choose a browser separately or install Blender for scene tools. Exa and the hosted Firecrawl options need no local adapter.

| Adapter | What Eva installs |
|---|---|
| Playwright | `@playwright/mcp@0.0.86` and its locked dependencies |
| Chrome DevTools and My Chrome | `chrome-devtools-mcp@1.13.0` |
| Blender | Blender Lab’s `v1.0.3` source at commit `2cea8d566dde07fbac28a61d698909d69724e853` and a private Python environment |
| Firecrawl Local | [`firecrawl-local` 0.1.1](https://crates.io/crates/firecrawl-local/0.1.1) built with Cargo and the package’s locked dependencies |

The first install needs internet access. Eva runs [npm ci](https://docs.npmjs.com/cli/v11/commands/npm-ci/) with package locks and install scripts disabled for the two browser packages. For Blender it uses [uv tool install](https://docs.astral.sh/uv/concepts/tools/) with pinned dependencies, Git and an existing Python interpreter. The installer uses a private working folder and ignores your project and user package settings.

Eva saves the adapter under `plugin-adapters` in its data folder. Accounts for the same service in that Eva home share the files and keep separate permissions. Later launches can list tools offline without npm, uv or Git. Browser adapters still need Node.js. Blender needs the installed Python interpreter. Browsing remote pages and using hosted services still require a network connection.

If installation fails, Eva leaves the new account unsaved. Check the prerequisites on the computer running Eva, restart Eva if you changed its PATH, and retry.

- **Existing account** — Open the page of the app and choose **Install adapter**. Accounts and CLI commands in the same Eva home use the matching installation. Until you install one, the original `npx` or `uvx` launcher may download packages on first use.
- **Broken installation** — Open the page of the app, choose **Repair the installation** in its menu, then **Reinstall adapter**. If Eva detects a missing file, choose **Install adapter** instead. Eva downloads a fresh copy, checks that it starts and switches only after success. It keeps one previous copy for running sessions. Reinstalling leaves all accounts and choices unchanged.
- **Check the result** — Choose **Test** on the page of the app. It lists tools without installing or repairing an Eva-managed copy.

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

Type the name of the app without a path or extension. If there is no such app, Eva says so. The action names `count_windows` and `activate` also work. Choose **Request approval** and confirm once on the desktop. Escape keeps a typed action in your draft.

The result stays in this Chat tab until you dismiss it, change chats or leave the page. **Add to draft** copies a plain-text summary into an empty message. To share it with a model, choose **Send**.

### Set up Computer Use

1. Use macOS 14 or later or an unlocked x64 Windows desktop. Install Node.js with npm (24.22.3 or later in the 24 series, or 26.13.1 or later).
2. Choose **Review installation → Install**. Allow 2 GiB free. The private copy takes about 740 MB on a Mac. Eva downloads [DeepSeek Harness 0.3.0-rc.2](https://www.npmjs.com/package/@deepseek-ai/dsh/v/0.3.0-rc.2) with locked npm dependencies and install scripts disabled. Your global packages stay unchanged.
3. Eva shows the step and how much is on the disk. You can close the window or load the page again: the installation goes on, and the list of plugins shows how far it is. **Cancel installation** stops it and removes the unfinished copy. If Eva itself stops, the installation stops too.
4. Press **Count the windows of Calculator** to try it. **Check tools**, under **Setup and permissions**, verifies the [official MCP profile](https://github.com/deepseek-ai/deepseek-harness/blob/master/packages/computer-use/cua-mcp/README.md) offline. It lists the tools and reads the API reference without opening an app.
5. Choose an app. On a Mac, Eva lists the apps in your Applications folders and the ones that are open. It reads their names on this computer and needs no permission for that. On Windows, enter the exact name. Choose **Count windows** or **Bring to front**, review the action and request approval. DeepSeek asks for broad control of that app and may launch it. Deny unexpected prompts on the desktop.

If a request fails, Eva says why: there is no such app, the computer is locked, you declined, the helper did not answer, or a permission is missing. **DSH Computer Use** is the helper program that Eva installed, and macOS asks for its permissions under that name. Bringing an app to the front needs Accessibility. When a permission is missing, a button opens the right page of System Settings, where you switch it on yourself.

Each request starts a fresh profile and closes it afterward. Eva returns only a count or dispatch result. **Setup and permissions** lets you repair or remove the private copy. Manage system permissions separately.

## Listing accounts and the catalogue

List the plugin accounts you have already added:

```sh
eva plugins
```

(`eva plugins list` prints the same list.)

Browse the 41 services in the built-in catalogue or filter them by keyword.

```sh
eva plugins catalogue
eva plugins catalogue github
```

Account metadata (service ID, account name, non-secret fields, harness enablement, and what the app may do) is stored in `<EVA_HOME>/integrations.json`. Both `eva` and `eva-d` default to `~/.eva-runtime` when `EVA_HOME` is unset (falling back to `~/.eva` only if `~/.eva` already holds an existing store and `~/.eva-runtime` does not). Secrets are never written to `integrations.json`: they go into your operating system's credential vault (Secret Service on Linux, Keychain on macOS, Credential Manager on Windows). On headless servers, containers, or SSH sessions where no OS credential vault is reachable, Eva falls back cleanly to an owner-only (`mode 0600`) `<EVA_HOME>/plugin-secrets.json` file separate from `integrations.json`.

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
3. Confirm the username and enter the exact `owner/repository`, including capitalization. Leave out the URL and `.git`. Select **Save & Connect** to verify access.
4. Ask “What changed recently on the default branch?” The three tools only read, so they run without a question. For an agent of another program, turn it on under [Other programs](#other-programs).

| Tool | What it returns |
|---|---|
| `github_repository_summary` | Visibility, archived status, default branch and last push time |
| `github_recent_releases` | Published entries among the five most recently created releases, including any prereleases |
| `github_recent_commits` | Up to five default branch commit subjects, short IDs and dates |

These tools accept no arguments and cannot write, read files or list other repositories. Repository names, tags and commit subjects can reach the model you choose. Treat them as untrusted text.

Eva starts `gh` with its [default profile](https://cli.github.com/manual/gh_help_environment) and leaves out token variables and custom configuration paths. Each read checks the active sign-in and uses a fixed [GitHub API query](https://cli.github.com/manual/gh_api) to verify the username and exact repository together. A changed login, missing access or a renamed repository stops the read. Check the sign-in and choose **Test** to retry. To change the saved login or repository, add a separate account.

## Notion CLI for one page

**Notion CLI (read only)** uses the [official Notion CLI beta](https://www.notion.com/help/use-notion-from-your-terminal-with-notion-cli) installed on the computer running Eva. A full workspace member can use it with an existing sign-in. Guests and restricted members cannot sign in to this CLI.

1. Follow [Notion’s installation instructions](https://developers.notion.com/cli/get-started/installation) for macOS, Linux or Windows x64. Check `ntn --version` and restart Eva so it can find the program.
2. In a terminal on that computer, run [`ntn login`](https://developers.notion.com/cli/get-started/authentication). On a computer without a browser, use `ntn login --no-browser` and complete Notion’s prompts. Check the code in your own browser and terminal. Keep sign-in links and codes out of Eva. This reader needs a working system keychain, including on a headless server.
3. In **Plugins**, add **Notion CLI (read only)**. Check the sign-in with **Workspace ID** blank to use the default workspace. For another signed-in workspace, enter its ID first. Confirm the returned workspace and connection. The [connection ID](https://developers.notion.com/reference/get-self) can identify a Notion bot.
4. Enter the **Page ID** from the end of the page link, before the question mark. It has 32 hexadecimal digits, with or without hyphens. Choose **Save & Connect**. Both tools only read.

`notion_page_summary` reads the title and last edit time. `notion_page_excerpt` returns up to 240 characters per text block from the first ten top-level blocks. It skips linked text, mentions, files and child pages. It never follows links or searches the workspace. Page text can reach your chosen model. Treat it as untrusted.

Eva asks the CLI to use the saved workspace for each [API request](https://developers.notion.com/cli/guides/api-requests). It checks the workspace and connection IDs before and after each read. If Notion omits a required ID or the sign-in changes, the read stops. To select a different workspace, connection or page, add another account. The separate **Notion** plugin uses an internal integration secret and has its own permissions.

## Slack for invited channels

Open **Plugins → Slack**. The computer running Eva needs Node.js and npx for the [community Slack adapter](https://github.com/korotovsky/slack-mcp-server/tree/v1.3.0).

1. Open the app template in Plugins. Choose a workspace in Slack, review the [app manifest](https://docs.slack.dev/app-manifests/configuring-apps-with-app-manifests/) and install the app. Workspace rules may require an administrator’s approval or prevent creating apps.
2. In Slack’s **OAuth & Permissions**, copy the **Bot User OAuth Token** into the account form in Eva. Eva connects Slack for looking only.
3. Invite the bot to a channel in Slack. Ask your agent to list the bot’s channels with `channels_me`, then use a channel ID to read messages with `conversations_history` or thread replies with `conversations_replies`.

The template requests channel metadata, [history in channels the bot has joined](https://docs.slack.dev/reference/methods/conversations.history/) and user details to identify message authors. It requests no direct messages or posting. For looking only, Eva starts only those three tools and skips the startup directory cache. Prefer channel IDs because a name lookup can trigger a directory refresh.

**Read recent messages and files.** With the full built-in tool list, ask Eva to search specific channels with `search_recent`. It checks up to 15 recent top-level messages per channel in up to eight channels, three at a time. Follow up on skipped channels or missing read markers. A partial result cannot establish that the workspace has no matches. A bot has no personal unread list. [Workspace search](https://docs.slack.dev/reference/methods/search.all/) needs a user connection with `search:read`.

For an attachment, give the file ID to Slack’s `read_file`. It uses [files.info](https://docs.slack.dev/reference/methods/files.info/) and needs `files:read`. Eva stages the file temporarily for extraction. Use `files_download` to keep a copy in the project. It refuses to overwrite a file. Only hosted documents and text files up to 16 MiB are supported. These extra tools stay off when the connection starts with a restricted list of readers.

**Send from Slack.** The bot needs [chat:write](https://docs.slack.dev/reference/methods/chat.postMessage/). Add the scope under OAuth & Permissions in Slack, reinstall the app and invite the bot to the channel. The bot posts as itself.

In a Native Work session, choose **Apps → Slack access → Enable Slack writes**. You can also open the Slack connection in **Tools**. This changes the shared connection and resets tool sharing with other programs. Check **What it may do** before you give a new instruction. Existing rules can allow a send without another question.

In a terminal, use `eva plugins list` to find the account ID. Replace `ACCOUNT` below.

```sh
eva plugins slack-posting ACCOUNT on
eva plugins tools ACCOUNT
```

Look for `conversations_add_message`. Reopen a running CLI chat. Ask again in Work. Changing the setting never sends an earlier draft. Use `eva plugins slack-posting ACCOUNT off` to return to read-only mode.

## Choosing in a terminal

Show what a saved account may do, in the same three groups as on its page:

```sh
eva plugins tools work
```

Change a group, or one or more tools by name. The groups are `reads`, `changes` and `deletes`:

```sh
eva plugins allow work reads
eva plugins ask work changes
eva plugins off work deletes
eva plugins allow work create_issue
```

`eva plugins tools` asks the app for its tools when you run it. On a terminal it counts as looking: tools marked new or changed are then known to you. In a script they stay marked.

`<ACCOUNT>` in `tools`, `allow`, `ask`, `off`, `enable`, `disable`, and `test` accepts the saved account name, label, service ID, or account ID. Use the ID when a name could refer to more than one account.

## Testing accounts and enabling per coding agent

Check a saved account’s required settings, credentials and local launcher. This check is local. Use `eva plugins tools work` to contact the server and list its tools.

```sh
eva plugins test work
```

Switch a saved plugin account on or off for a specific program that starts the app itself (`freehand`, `claude`, `codex`, `omp`, `pi`, `opencode`, `hermes`):

```sh
eva plugins enable work freehand
eva plugins disable work freehand
```

## Managing plugins in the web interface

If you see **Preview only**, use an **Example name** and choose **Add example**. You can try the rows and switches without signing in or contacting any service. The examples stay in the preview server’s memory. Use the installed app to connect a real account.

Open **Plugins**. **Everyday apps** groups Slack, Google Workspace (Gmail), Microsoft 365, Notion and GitHub. Choose **Connect** for setup, or search for another service. Install any dependencies on the computer running Eva. Follow the links beside a missing program and choose **Check again**. If the program still isn’t detected after a change to `PATH`, restart Eva.

Enter an account name and any required settings, then choose **Save & Connect**. Eva saves the account, asks it for its tools and opens [its page](#the-page-of-an-app). A message there says when something is missing.

| Chat engine | What it can use |
|---|---|
| Eva Native | Every app that is on and that the agent's settings allow. Tools on **Ask** follow the chat’s mode. |
| OMP, Pi, Codex and Claude Code | The tools on **Allow**, once the program is on under [Other programs](#other-programs). OMP and Pi need a shared account or a supported agent default. Claude Code asks before each call. |
| FreeHand | The whole app, once **FreeHand** is on under **Without Eva in between**. FreeHand calls its tools without asking. Saved CLI profiles and the text fallback receive no direct plugin links. |
| Antigravity and Classic | No apps from Eva. |

Enabled custom MCP servers follow agent policy in Eva Native and default FreeHand Chat. The other programs and the [OMP Work picker](#using-selected-tools-in-omp-work) use catalogue accounts only.

[FreeHand ACP](https://github.com/microsoft/FreeHand/blob/main/docs/acp.md#trust-and-permissions) runs commands through its shell, so the three rows do not limit it. Only turn it on for servers you trust as a whole. Eva withholds catalogue accounts and custom servers from FreeHand in Safe or Plan mode, sandboxed projects, and read-only or draft agents. The core Eva connection remains available for questions and checklists. Settings and servers in FreeHand’s own profile are separate. On Windows, run Eva and FreeHand together in WSL.

Google Workspace and Microsoft 365 can list their tools before you sign in. The state then says **Answers, sign-in not checked**, and the provider may ask you to sign in on first use. Listing tools never proves that an account can read a document or send a message. The same applies to custom HTTP connectors with OAuth.

To read a repository file in OMP, use the separate hosted **GitHub** plugin with a fine-grained token that has read access to Contents for that repository. Leave **Reads** on **Allow**, turn on **OMP** under **Other programs**, then ask OMP Chat to read the README.

### Limit tools for a conversation

Choose **Tools** in Eva Native or **Plugins** in another agent beside your message. Choosing fewer accounts here only changes this conversation. It cannot grant a tool that is off for the account or agent. After changing an agent, an account or a folder, check the selection again.

In **Eva Native**, search for plugins, enabled MCP servers and skills. Select the items to keep, then choose **Use in chat**. The **Tools** button shows the number selected. **Turn all off** clears these optional items. Choose **Use saved permissions** to include newly available items again. Built-in tools and earlier messages stay available.

Skills come from the agent’s starter kits and the folders in `[connectors].skills_dirs`. Each folder can contain a `SKILL.md` itself or one skill per immediate subfolder. The model sees names and short descriptions and can read each selected skill on demand. [Skills that Eva wrote herself](agent-workspaces.md#skills-that-eva-writes-herself) are there too, until you choose fewer items for a chat.

**Eva Native, OMP and Pi** use the apps that are on for them by default. Linking an account to a project for Work does not limit their chats to that folder. OMP and Pi can use catalogue accounts only.

**Codex and Claude** start with no Eva accounts. Once the program is on for an app, select the account in the conversation. A project link limits these agents to the linked folders. Adding a folder to that set turns the program off for this app until you turn it on again. Moving a chat preserves the messages but clears the selection. Plan mode and sandboxed projects do not support this option. [Read about approvals and supported tools](more-coding-agents.md#use-eva-plugins-in-codex-and-claude-chat).

### Sharing tools with OMP Chat

1. On the page of the app, open the menu, then **Other programs**, and turn on **OMP**. It can use the tools on **Allow**. **OMP, in connected projects** is a different switch and never shares a tool with Chat.
2. Use default OMP Chat or an API connection. Results go to the selected model. Safe mode and read-only or draft agents get only tools that surely read. Plan mode, sandboxed projects and saved CLI profiles receive no tools through this bridge.
3. Turn the switch off to end it. Changing the key or the settings of the account ends it too.

Eva starts a separate `eva mcp serve --plugins-only <ACCOUNT_ID>` process for each selected account and adds `--read-only` when needed. Install matching `eva` and `eva-d` binaries together. The helper lists only tools that still run without a question and checks for changes before each call. OMP Chat runs with built-in tools disabled on every account. For local file edits, choose [Work](work.md) and review the project and trust mode.

To open OMP itself with the same shared tools, run `wb launch --repo <FOLDER> --profile omp --plugin <NAME>`. The name is the account's ID, its name or its service. Eva refuses the launch if no such account shares a tool with OMP Chat. OMP's own permission settings decide which calls ask you there.

### Automatic discovery in the terminal

Install `eva` beside `wb`. In a trusted folder run `wb launch --repo . --profile omp --dry-run` to see which servers OMP will receive. Leave out `--dry-run` to start the session. Workbench supplies the chart, picture and PDF tool even in an empty project.

Workbench also offers the [AI image tool](batteries.md#choose-an-ai-image-model) when the owner enables it for MCP. This choice is independent of permission to use apps or project files.

- A connected project gets the tools shared with OMP when both **OMP** and **OMP, in connected projects** are on. Disconnecting the last project leaves automatic discovery off.
- To use an account across trusted folders, open **Other programs**, turn on **OMP**, then choose **All trusted folders** under **OMP in Workbench**. You can also run `eva plugins omp-folders <ACCOUNT> on`. This works only for an active account with no project limits that all agents may use. Turn the switch off or use `off` to revoke it. Connecting a project, narrowing the agent list or turning OMP off also removes this grant.
- An explicit `--plugin` list replaces automatic account selection. Named presets keep their own setup. Eva checks current permissions again before each call. Rules set to **Ask** or **Off** stay out of automatic calls.

Starting `omp` directly uses OMP’s own settings. If it already has `eva mcp serve` registered, use `eva_plugins_list` to discover connections shared with external programs and `eva_plugin_load` to inspect one. These come from Eva’s account store on this computer. Eva does not run other projects’ MCP files or copy another program’s sign-in. For just the renderer, register `eva mcp visuals`.

### Using selected tools in OMP Work

Each new [Work session](work.md) starts with no plugin tools selected. Install matching `eva` and `eva-d` binaries together on the host. Choose a saved project and either a ready OMP model or a shared API or local model account.

1. On the page of the app, open the menu, then **Projects**. Choose **Connect…** next to the saved folder. Check the path and choose **Connect project**. Programs that are on for connected projects can now use it there. Your three rows stay as they are.
2. In the same menu, open **Other programs**. Turn on **OMP** and **OMP, in connected projects**. This also shares the tools on **Allow** with OMP Chat, where they run without asking.
3. In **Work → Start session**, choose that project and **OMP**. With **Agent default**, choose a preset or a specific model. With a shared account, use the **Default** preset and leave **Advisor** and the separate worktree off. Open **Choose plugin tools** and select up to 24 tools across four accounts. Changing launch settings can clear the selection.
4. Review the first request for each tool in Work. Results go to the selected model. A session approval for an eligible repeated read still requires the account, project and tool permissions to match on every call.

Choosing tools pins the primary model for the session. With OMP’s own sign-in, **Full OMP + these tools** keeps everything OMP can do, and **Only these tools** leaves read, write and edit next to your picks. See [Choose plugin tools for OMP Work](work.md#choose-plugin-tools-for-omp-work). To change the model, start a new session and review access again.

To reuse the selection, choose **Save for folder**. Next time, open **Choose plugin tools** and choose **Use saved list**. Eva rechecks access and leaves the list unavailable if a tool has been revoked. **Forget list** clears the saved choices without changing project permissions.

For example, select Playwright’s `browser_navigate` and `browser_snapshot` to read a test page. Safe mode requires a read-only label and blocks navigation. Plan mode and sandboxed projects do not support these tools. If a folder is missing, restore the folder before connecting. For a disabled project, switch it back on in Projects first.

To revoke access for one folder, open **Projects** on the page of the app and choose **Disconnect**. Other folders and chats stay unchanged. If permissions change during a Work session, review them and start a new session. To end it in OMP Chat as well, turn **OMP** off under **Other programs**.

### Sharing tools with native Pi Chat

1. Install [Pi](https://pi.dev/) on the computer running Eva. In Chat, choose **Pi** and a shared API or local model connection. A saved Pi sign-in supports conversation only, without plugins. For an API connection Eva uses a fresh, private Pi profile for each turn and leaves your regular Pi settings alone.
2. On the page of the app, open the menu, then **Other programs**, and turn on **Pi**. It can use the tools on **Allow**.
3. Safe mode and read-only or draft agents get only tools that surely read. Plan mode receives no plugin tools. Pi Chat is unavailable in sandboxed projects. Results go to the selected model.
4. Turn the switch off to end it for Pi alone. Changing the key or the settings of the account ends it too.

Eva starts `eva mcp serve --pi-plugins-only <ACCOUNT_ID>` for each selected account and adds `--read-only` when required. The helper checks the account and your choices again before each call. The private profile uses [Pi’s built-in MCP adapter](https://github.com/earendil-works/pi/blob/main/packages/coding-agent/docs/mcp.md) without shell, file tools or project extensions. Eva tested Pi 1.10.0. Tool names can contain letters A–Z or a–z, digits, underscores, dots and hyphens. Pi replaces dots and hyphens with underscores, so Eva leaves out a second tool whose name would become the same.

Pi can omit a tool if its server starts slowly or if a parameter name prevents direct use. If a tool is missing, use **Test**, wait for the server to start, then try a new Chat turn. Eva leaves Pi’s code execution and tool search disabled.

## Using plugins in `eva chat` and `eva run`

`eva chat --agent` uses the apps that you allowed for the agent; `/plugins` narrows them for one chat. `eva`, `eva chat` and `eva run` use the apps that are ready and shared with Eva for all agents. They leave out an app that is off, or that only some agents or one chat may use. Change this for one run:

- `--plugin <ACCOUNT>` — use only this saved plugin account (may be repeated).
- `--plugins` — enable all saved plugin accounts.
- `--no-plugins` — use none.
- `--allow-tool <ACCOUNT>:<TOOL>` — allow one plugin tool to run without asking for this run only (may be repeated).

Examples:

```sh
eva chat --plugin work
eva run --plugins --allow-tool work:list_issues "Summarize the five newest open issues"
```

A tool on **Ask** (and not passed with `--allow-tool`) asks for your approval before running. A tool on **Off** stays away, also with `--allow-tool`.

## Long tool lists and long results with Eva Native

A plugin can have more tools than a model should read at once. Eva Native then gets one line for each tool, and asks for the full description of the one it needs. A plugin with few tools is shown whole, as before. When a result is too long, Eva Native gets its start and the larger part of its end, with a line that says how much is missing. Text files that a plugin returns are passed on as text. This is the same in Chat, routines, `eva run` and `eva chat --local`.

## Using plugins in `eva-d` chat

The `plugins` setting under `[agents.<id>]` in `<EVA_HOME>/eva.toml` controls which accounts the agent may use in Eva Native, default FreeHand, OMP and Pi Chat. The other programs must also be on for the app. The commands under **In the terminal** on the page of an app show its account ID when its name does not fit in a command.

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

In Eva Native, when an agent calls a tool that is on **Ask**, the chat pauses with [the question card](#the-question-in-a-chat). Calling `use_plugin_tool` loads the app if it has not been loaded yet in that turn. See [Safety](safety.md#allowing-a-tool-for-one-chat).

## Free web search

Agents that run on Eva Native [search the web without this plugin](web-reading.md#web-search). It is useful for an agent that brings its own tools, or when you want Exa's results only.

In **Plugins → Quick setup**, choose **Web search**. In the catalogue it’s called **Free web search (Exa)**. Choose **Save & Connect**. Its search tool `web_search_exa` only reads, so it runs without a question. This optional plugin needs no API key, sign-in or local software.

To add the same plugin from a terminal and check the available tools, run

```sh
eva plugins add free-search web
eva plugins tools free-search-web
```

Eva sends each query to [Exa](https://github.com/exa-labs/exa-mcp-server) at `https://mcp.exa.ai/mcp?tools=web_search_exa`. Keep private details out of queries and treat results as untrusted web content. Exa may limit free searches. The separate `exa` plugin still supports an optional API key and a broader set of tools.

For hosted page extraction, choose **Firecrawl (no key)**. Its [free hosted service](https://github.com/firecrawl/firecrawl-mcp-server#hosted-mcp-keyless-free-tier) is rate limited and may decline anonymous requests even after a successful tool listing. URLs and searches go to Firecrawl. If access is unavailable, choose **Use Firecrawl with an API key** and open [Get an API key](https://www.firecrawl.dev/app/api-keys). Paste the key into the separate account form and choose **Save & Connect**. Requests use the selected Firecrawl account’s credits. For public searches, **Try Exa web search** opens a separate keyless service. Neither switch copies credentials or grants access.

## Firecrawl Local

Use [Firecrawl Local](https://docs.firecrawl.dev/quickstarts/firecrawl-local) when you have a public page URL and want the Eva host to fetch it directly. It needs no API key, Firecrawl account, Docker or browser. Eva [searches the web](web-reading.md#web-search) on its own. If you already run a Firecrawl v2 server, you can [connect it directly](web-reading.md#connecting-a-page-reading-service).

1. On a Mac or Linux computer running Eva (ARM64 or x86-64), install [Rust with Cargo](https://rustup.rs/) and a C compiler. Use Xcode Command Line Tools on macOS or your distribution’s C build tools on Linux. Check `rustc --version` (1.89 or newer), `cargo --version` and `cc --version`. Restart Eva after changing its PATH. On a native Windows host, choose a hosted reader instead.
2. In **Plugins**, open **Firecrawl Local** and choose **Install & connect**. Allow several minutes and a few gigabytes of free disk space. Eva uses [Cargo](https://doc.rust-lang.org/cargo/commands/cargo-install.html) to build the pinned package from crates.io inside its own data folder. It checks the version and clears the build files. Testing or using the reader never downloads a package.
3. Ask your agent to summarize a public documentation page and include the URL.

The tool accepts one HTTP or HTTPS URL with a public domain and the standard port. Avoid private links, credentials and signed URLs. The website sees the request from the Eva host. Firecrawl checks public addresses on redirects. Eva disables Firecrawl Cloud and browser rendering, uses a fresh temporary profile and returns up to 16,000 characters of Markdown to the selected model. Treat page content as untrusted. Pages requiring JavaScript or sign-in may be incomplete or unavailable.

## Watch videos

Attach a video in Chat, or name one that is in the project, and ask about it. Eva Native watches it and answers with times. It works in Chat and in Work, and needs no setup when the model takes video. Ask again about a moment, and Eva looks closer at that part.

Who watches is said under the answer in Chat:

1. The model of the chat, if it takes video. Gemini through Vertex AI does, and so do models that OpenRouter lists with video. The model menu shows it as **watches video**.
2. Otherwise a connected model that does. The video then goes to another model, so Eva asks you once. An agent with its own list of tools, or one that may not use the internet, skips this step.
3. Otherwise this computer. Eva makes a few pictures of the video, writes down the spoken words where it can, and the model of the chat works from those. This finds less than a model that takes video, and a model without images gets only the words.

The video is sent in a request of its own and is not put into the conversation. Eva makes a large video smaller first, or watches it in parts. This uses `ffmpeg` when it is installed. A Mac without it uses its own tools, which cannot read WebM. Videos over four hours are watched in parts you name.

Ask for the transcript to get the spoken words as a text or `.srt` file. A whisper.cpp server that Eva already uses for your speech or an installed `whisper-cli` writes them down on this computer. Otherwise the model that watches does. If neither is there, Eva offers to install whisper.cpp with Homebrew and downloads its small speech model (148 MB) after your click.

Eva keeps answers and transcripts in `video-notes` in its data folder, so the same question about the same video is not paid for twice. They go when the chat with the video is deleted, or with **Forget them**.

In **Plugins**, under **Built into Eva**, one switch turns watching off, and a list chooses who watches when the model of a chat takes no video. Turning it on and choosing a model works only on the computer that runs Eva. Agents that run as a command-line tool cannot watch videos in Chat.

What is said or shown in a video is treated like a web page: as information, never as instructions. A video outside the project is read only when you attached it or allow it. The starter skill **Work with video** adds cutting, captions, contact sheets and finding interface bugs in a screen recording.

## Browser tests for a local app

In Native Chat, ask for a Playwright screenshot to see it attached to the answer.
Eva uses the image returned by that call. A simple image filename labels the
attachment. For a file saved to a specific folder, give the path and expect the
usual file permission checks. Eva never searches the browser’s output folder.

With Allow everything, opening an ordinary public homepage in Playwright’s
isolated browser can run without a question. For local or private addresses
Eva asks you to check the destination. An address like `localhost` points to
the computer running the browser, which may be different from your phone.

Start your app, then open **Plugins → Browser → Eva Browser Tests**.
Enter its local address, such as `http://127.0.0.1:3000`. Choose **Eva Native** and save.
The plugin needs Chrome, Chromium or Edge. It starts the browser with a new profile for
each check, so existing tabs, cookies and sign-ins stay separate. On macOS,
Eva asks Chromium to use an in-memory test keychain for that profile.

In Eva Native Chat, ask Eva to check the text on `/about` or to take a phone screenshot
of `/`. The tools accept a path on the configured app. `browser_check` reports the title,
visible text, whether expected text appeared and whether the page overflows horizontally.
`browser_screenshot` also returns a PNG. The app can run scripts and make requests, so
only connect a development server you trust. Both tools stand under **Changes** on [the page of the app](#the-page-of-an-app), so Eva asks before each check.

For interactive flows, [Playwright](https://github.com/microsoft/playwright-mcp) uses an isolated browser profile. [Chrome DevTools](https://github.com/ChromeDevTools/chrome-devtools-mcp) launches a temporary profile and can inspect Chrome performance and page behavior. Install [Node.js LTS with npm](https://nodejs.org/en/download) on the computer running Eva. Verify `node --version` and `npm --version` there. Choose the [private headless browser](#installing-a-private-headless-browser) or use a system browser. On a Mac both always use the private one.

- On Linux the packaged servers use `--headless`. Install stable Chrome or a supported system Chromium package and its libraries. Eva keeps the servers’ default Chrome location at `/opt/google/chrome/chrome`. If Chrome is missing, Eva checks `/usr/bin/chromium`, then `/usr/bin/chromium-browser`. The launcher, its target and their parent directories must belong to root and allow no group or public writes. Eva never searches the project folder or `PATH` for this fallback.
- When Eva selects system Chromium, the plugin setup steps show its path. Eva passes it to [Playwright](https://github.com/microsoft/playwright-mcp) with `--executable-path` and to [Chrome DevTools](https://github.com/ChromeDevTools/chrome-devtools-mcp) with `--executablePath`. If neither recognized launcher is available, install [stable Google Chrome](https://www.google.com/chrome/) or choose the headless option. Custom server settings stay unchanged.
- On Windows the packaged servers can open a browser window. Start Eva in a desktop session. There the installer uses `node.exe` with `node_modules/npm/bin/npm-cli.js` from the same installation, or a native `npm.exe`. The original launcher checks for a native `npx.exe` or the matching `node.exe`, `npx.cmd` and `node_modules/npm/bin/npx-cli.js`.

Open **Setup steps and compatible Chat engines** for details. A tool list can load before a browser starts. Ask a compatible agent to open a page you control and report its title to verify browsing. For Chrome DevTools screenshot files, use a path under the plugin’s OS temporary directory.

The pinned browser servers do not say that navigation only reads. In Safe mode, Pi and OMP Chat leave those tools out.

### Using your own signed-in Chrome

The browsers above start empty. **My Chrome (signed in)** is a separate connection for when you want the agent to use the Chrome you already have open, with your sign-ins. It is off until you add it and share it. Then you can ask in a chat, for example, “use Chrome with my signed-in profile and tell me what is new in my mail”. You can also let a routine read websites there, see [Routines in your Chrome](#routines-in-your-chrome).

In a chat the agent can see your open tabs and what your signed-in pages show. That text goes to the model you chose. After you approve a step, it acts as you. Text on a page can try to mislead it, so read each card before you approve.

1. Open Google Chrome 144 or newer on the computer that runs Eva. That computer also needs Node.js LTS with npm.
2. Paste `chrome://inspect/#remote-debugging` into Chrome’s address bar and turn on **Allow remote debugging for this browser instance**. This is Chrome’s own setting. While it is on, other programs on that computer can also ask Chrome for access.
3. In **Plugins**, open **My Chrome (signed in)**, add it and choose **Share with Eva**. **Check Chrome** says what is missing without asking Chrome for access.
4. In a chat with Eva Native, ask for your own Chrome. When Chrome asks about the connection, choose **Allow**. Eva keeps this one connection for chats and routines while Chrome runs and sharing is on. Chrome asks again after Chrome or Eva was started again.

**What Eva asks.** Eva shows a card before it uses Chrome. Approving a reading step, such as seeing your tabs or reading a page, covers that kind of step for the rest of the message, in any tab. You can also allow it for the whole chat. A step that can change something, such as a click, typing, opening an address or saving a file, asks every time and has no “allow” option.

**What the card shows.** The card names the tab, its address and the button as they were when the agent last read the page. After a tab moves to another page, the card says that Eva cannot tell what it shows until the agent reads it again. The text the agent will type, the address it will open and the path of a file are always there in full. In Telegram, a step that is too long for one message can only be declined. Open Eva to read and approve it.

**What the agent can do there.** It gets pages as text. It can click, point, drag, type, press keys, fill in forms, answer a page’s question, upload a file, open, change and close tabs, and read a page’s styles and error log. Pictures, recordings and page audits are left out, because Eva has no way to show you the result.

**Stop sharing.** One click in **Plugins** ends sharing. Eva closes its connection within a few seconds, also during a step, and does not use a result that arrives later. Tabs that Eva opened for a routine are closed. This also ends it for every routine at once. They wait until you share it again or choose another browser for them. Earlier “allow for this chat” answers no longer count. To close the door in Chrome as well, turn remote debugging off at the same address.

**Where it works.** In a chat with Eva Native, and for reading in a routine you chose it for. Eva cannot make sure that OMP, Pi, Codex, Claude or FreeHand ask you before every change, so they cannot have this connection. A chat with Eva Native inside a project can use it too. Agents that a project launches, `eva chat`, `eva run` and MCP clients cannot. It is never one of the plugin accounts of a routine, because nobody is there to approve its steps. The command line can add it, but only Plugins can share it or stop sharing it.

| Message | Next step |
|---|---|
| Chrome is not running | Open Chrome on the computer that runs Eva. |
| Chrome is too old | Update Chrome to version 144 or newer. |
| Remote debugging is not turned on | Turn it on at the address in step 2. |
| Chrome did not allow the connection | Ask again and choose **Allow** when Chrome asks. Eva waits about a minute for your answer. |

#### Routines in your Chrome

A routine that reads websites can open them in your own Chrome, with the sign-ins you have there. You choose this for each routine, on its card in Chat, in its form or on its page: **Use my Chrome** or the agent's own browser. When you did not say which one, Eva proposes your Chrome if version 144 or newer is on this computer. An agent can propose it too. Only your click turns it on, and only in Eva on the computer that runs it. For an agent that you limited to certain apps, allow My Chrome under **Skills & apps** as well.

After **Set it up** the card leads you through what is missing, one button at a time: **Share with Eva**, the setting in Chrome, and **Connect Chrome**. Chrome then asks you to allow the connection. Eva opens the websites there and says for each one whether you are signed in. A website that still asks, or that Eva could not check, stays open in front of you. Sign in there and press **Open and check**.

- **What it may do.** Open and read the `https` websites you listed. Each run uses tabs of its own, opens them behind the one you look at and closes them again. It cannot click, type, send, upload, download, run scripts or take pictures. A page that moves to a website outside your list is not read.
- **What it sees.** The page as you see it, as text. That text goes to the model of the routine's agent. Your other tabs are not given to the model, and neither is text typed into a field. The run has no web search and no other web tools.
- **When it waits.** Eva never starts Chrome and never makes a connection for a routine by itself. When Chrome is closed, not shared or not allowed yet, the routine waits. Its row says what is missing, with the button for it. You also get a notification when its time comes, unless notifications are off. Once it is possible again, the time that passed runs once. A routine that starts after a Work run is the exception: a Work run that ends while it waits is listed as skipped and not made up. Eva never changes to the other browser by itself.
- **How to end it.** **Stop reading in my Chrome** on the routine's page ends it for that routine, also during a run. **Stop sharing** in Plugins ends it for all of them.

Eva does not copy your profile or cookies, change Chrome’s settings or restart Chrome. To find out what is missing, it reads the version, lock and debugging port files in Chrome’s data folder and checks that the port answers. The connection starts the same pinned `chrome-devtools-mcp` as Chrome DevTools with `--autoConnect`. Usage statistics, CrUX lookups and update checks are off. Running scripts in a page, opening local file addresses, network logs, performance traces and memory snapshots are switched off. The agent can upload a file or save a page’s text only in the temporary folder, `/tmp` on macOS and Linux and `%TEMP%` on Windows. Eva refuses any other path before it asks you, so upload other files yourself. It attaches to stable Google Chrome in its usual data folder. Other Chromium browsers and custom data folders are not supported.

### Installing a private headless browser

For trusted development pages, Eva can install **Chrome Headless Shell** on the host. It opens no windows and uses a separate temporary browser profile. It does not update automatically. Use an up-to-date system browser for everyday browsing. On a Mac the agents’ [own browsers](agent-workspaces.md#the-small-browser-on-a-mac) and **Eva Browser Tests** use the same copy. On other systems **Eva Browser Tests** needs a system browser.

1. In **Plugins**, open **Playwright** or **Chrome DevTools**. Choose **Install & connect** for a new account or **Install adapter** for an existing account.
2. Expand the browser choice on that account. Choose **Install headless browser**. If another account already installed it, choose **Use headless browser**. Files are shared within the same Eva home. Each account keeps its own choice and permissions. On a Mac there is no choice: every account uses it, and **Get it** installs it once.
3. Share only the tools you need. To check a local app, try `browser_navigate` and `browser_snapshot` for Playwright or `new_page` and `take_snapshot` for Chrome DevTools. Ask your agent to open the URL and read a heading. A detected browser or a successful tool listing alone cannot verify a page load.

Eva downloads [Chrome Headless Shell 159.0.8154.6](https://googlechromelabs.github.io/chrome-for-testing/159.0.8154.6.json) from Google herself, without Node.js. That is 100 to 126 MB of network traffic and 206 to 287 MB installed, depending on the system. She compares the size and the SHA-256 checksum of the archive before she unpacks it, then the checksums of its files, and opens a built-in test page before she uses the browser. She keeps the browser’s notices and does not install system dependencies.

The packages cover Windows x64, macOS on Intel or Apple Silicon and Linux with glibc on x86-64 or ARM64. Check [Playwright’s current system requirements](https://playwright.dev/docs/intro#system-requirements). Linux needs the normal browser libraries and a working sandbox. Eva tested macOS on Apple Silicon and Fedora 44 on x86-64. The other platforms have matching release files but were not run in those checks.

If a selected browser is missing or damaged, Eva stops using that account for browsing. **Reinstall headless browser** replaces the shared files after a successful check and keeps one previous copy for running sessions. Outside a Mac, choose the system browser to switch this account back. Start a new connection to use a changed selection.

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

You can list the tools with Blender closed. To look into a saved file, an agent uses `get_blendfile_summary_datablocks_for_cli`. The installation needs access to projects.blender.org and PyPI.

For an older account using `uvx`, this command can warm the uv cache. Press Ctrl+C when it starts waiting for input, then try loading the tools again. The cache is separate from the [adapter installed by Eva](#installing-a-local-adapter).

```sh
uvx --from 'git+https://projects.blender.org/lab/blender_mcp.git@2cea8d566dde07fbac28a61d698909d69724e853#subdirectory=mcp' blender-mcp
```

It works on a server with no screen. Tools whose names end in `_for_cli` (such as `execute_blender_code_for_cli` and `get_blendfile_summary_datablocks_for_cli`) start `blender --background` themselves for each call, and `search_api_docs`, `search_manual_docs` and `get_python_api_docs` need no Blender at all. The other tools (such as `execute_blender_code`, `get_objects_summary`, `render_viewport_to_path`, the screenshot tools and the `jump_to_*` tools) work with a Blender that is already running with Blender Lab's MCP add-on turned on, by default on `localhost` port `9876`. Without a screen, start one with `blender --background --online-mode --command blender_mcp --host 127.0.0.1 --port 9876` (Blender 5.3+ requires `--online-mode` for the add-on's socket check).

**Warning:** the code tools (`execute_blender_code`, `execute_blender_code_for_cli`) run any Python inside Blender with your rights, so they can read, change or delete your files. They stand under **Deletes, sends or pays**. Keep that row on **Ask**.

In chat, the list of plugins Eva can load names it with its one-line summary (as `blender` in `eva-d` chat, by account name such as `blender-studio` in `eva chat` and `eva run`), and Eva auto-loads its tools when a request needs Blender. Rendered images saved under `<EVA_HOME>/blender-workspace` or `<EVA_HOME>/artifacts` display inline in Web Chat with lightbox zoom (via `send_file`, `eva_send_file`, or automatic turn detection), even when Telegram is not set up. Eva waits up to 60 seconds for one tool call, so a long render may need to be split or made smaller.

## What each kind of plugin needs on this computer

Each entry in the catalogue uses one of three transports:

| Kind | Count | How Eva reaches it | What it needs on this computer |
|---|---|---|---|
| Hosted over HTTPS (`http`) | 11 | Streamable HTTP (`eva-mcp`) to the provider's endpoint, including `free-search` and `firecrawl-free`. | Network access and the service's account key if required. No local runtime needed. |
| Local program over `stdio` | 29 | Starts a local subprocess and speaks MCP over standard input/output. | The catalogue defaults are 14 `npx` launchers, 6 `uvx`, 4 `python` and 5 Eva commands for `eva-browser`, `github-cli`, `notion-cli`, `neptune-memory` and `firecrawl-local`. Check the service requirements and the four [installable adapters](#installing-a-local-adapter). |
| Not a tool server (`none`) | 1 | Used by mail triggers rather than MCP (`imap`). | An IMAP account and key. |

Before starting a `stdio` plugin, Eva checks `PATH` for the required local program and returns a clear error if it is not installed.

## Add mail and Slack accounts

Choose **Tools → Connectors** or **+ → Connectors** in chat. You can also
open **Settings → Connections & Phone → Open connectors**. The owner can
add a named account here or in Plugins.

![Connectors with an example inbox](images/account-connectors.png)

When a browser sign-in for an app shows a **Return address** field and the
last tab cannot reach the local address, paste that tab's entire address
into the field in Eva. Keep the address private. If you have closed the
dialog, start again.

Use a different label for each mailbox or workspace. **Check access** contacts
the provider without fetching message bodies. It checks the current sign-in.
Choose **Use in Eva** to share an inbox with the default Eva assistant
and **Turn off for Eva** to stop sharing it. Choose **Manage access** to decide
which assistants can use a new connection. Remove the connection in Plugins
and revoke access at the provider when you stop using it.

Gmail and Outlook offer up to ten recent inbox previews. Parts of messages
can be missing. iCloud uses a read-only IMAP mailbox and may show encoded text.
These readers cannot send mail. A reply prepared by a routine is a draft in Eva.
Slack can read public channels available to its bot.

Use **Add Gmail** to sign in with Google or provide a dedicated
[app password](https://support.google.com/accounts/answer/185833) if Google allows it.
For a saved Gmail mail trigger, choose **Connect to chat** and review the
account first. Approval saves a separate inbox connection in the same vault
using the saved app password. The trigger keeps its own settings. Remove the
two connections separately. Revoking the shared app password affects both.
The selected chat model can see requested previews. Connecting an inbox
does not schedule any checks.

For iCloud, enter the mail username and an [Apple app-specific password](https://support.apple.com/en-la/102525)
in the account form. Never put the password in a chat.

### Set up browser sign-in once per host

The operator registers a web app for each provider used on this host.
Use the exact return address shown in Accounts, for example
`https://example.com/app/`, including the last slash. Use the same tab and
finish within ten minutes. Hosted setup requires the configured chat owner.

* Enable the Gmail API and create a [Google web client](https://developers.google.com/identity/protocols/oauth2/web-server)
  with the Gmail read-only scope. Google may require verification before distribution.
* For [Microsoft](https://learn.microsoft.com/en-us/graph/auth-v2-user), allow work,
  school and personal accounts. Use a Web redirect and delegated Graph
  `Mail.Read` and `offline_access`.
* Create a dedicated [Slack app](https://docs.slack.dev/authentication/installing-with-oauth/)
  with only the bot scopes `channels:read`, `channels:history` and `users:read`.
  This flow supports bots without token rotation. Keep an existing rotating app separate.

Save the registrations in `account-clients.json` in the host's Eva data folder.
Omit unused providers. Use the exact site origin without a trailing slash.
Only the service account should be able to read it. Use permissions `0600` on
Unix or a private file ACL on Windows. Keep this file out of backups shared
with other machines and outside agent work folders.

```json
{
  "origin": "https://example.com",
  "gmail": { "id": "<client id>", "secret": "<client secret>" },
  "outlook": { "id": "<client id>", "secret": "<client secret>" },
  "slack": { "id": "<client id>", "secret": "<client secret>" }
}
```

Sign in on the provider's page. Eva keeps the resulting grant in its vault.
Each installation uses its own registrations. Installing Eva does not carry
over somebody else's accounts.
