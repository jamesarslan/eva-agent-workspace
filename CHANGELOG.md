# Changelog

All notable changes to Eva are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.32.0] - 2027-01-02

**Public beta** · [Install Eva](docs/getting-started.md) · [Choose access for one session](docs/work.md#starting-a-session) · [Set up a linked phone](docs/messaging.md#use-a-linked-whatsapp-device)

Start with a question in Chat. When you need a change, open Work, check the project and choose what the agent may do. You can try different settings without changing how the next session starts.

### Changed

- The Work launcher saves settings only when you choose **Save as project defaults**. You can turn off **Allow everything** during a session. It cannot become the project default. Previously saved Turbo settings no longer start a session with full access.
- Check access with `/mode status` in an attached Work terminal. A mode change removes the previous grant. The launcher and terminal reject access the selected program cannot enforce.
- Review [connected apps](docs/plugins.md), the agents that can use them and the accounts available to each. Choose an [image model](docs/batteries.md#choose-an-ai-image-model) separately from the model that answers. The image provider can charge for each request.

### Fixed

- Playwright follows **Allow everything** in Native Work for ordinary public pages, project HTML previews and local servers Eva can verify belong to that session.
- Work handovers and interrupted tasks keep the latest request, unfinished tasks and command results. Paused and denied work stays stopped.
- Verified hub owners can use a bot’s notes and search its previous chats with recall enabled. Linked phone chats stay out of automatic recall after disconnection.
- Removing a WhatsApp sender retires their personal notes and access to previous chats. A repeated delivery attempt cannot resend the same file to the same person in one turn.
- Battery checks skip paused and restricted connections. A dropped connection during local model discovery no longer stops the command.
- Native presets check the selected account and show the difference between a configured default and a ready model. Backups respect your provider choices and cannot give routines more access.

### Added

- [Automatic Dream](docs/web.md#project-assistants-and-dream-mode) waits for Chat and Work to go quiet. After a restart, it can pick up eligible reviews that were waiting. Review and undo changes in the bot’s memory.
- Start [remote Work on Windows](docs/other-computers.md#windows) over SSH and review PowerShell commands on both computers.
- Use `eva work start PROJECT --trust edits` for one session. Add `--remember` to make that the project default. For an inspection without edits or commands, choose **Read only** with Eva Native project tools.
- Eva can [make charts, schedule pictures, simple drawings and PDFs](docs/batteries.md#make-a-chart-picture-or-pdf) as part of a reply. The built-in `visuals` battery works locally in Native Chat, Native Work and the terminal. Connected command-line agents can also return attachments in Chat. Other agents can use `eva_create_visual` over MCP.
- Verified hub owners can opt in to **Allow everything** for one Native chat. Open the shield to start Work, or choose **+ → Include another chat** for context.
- On Unix, [connect a dedicated WhatsApp number](docs/messaging.md#use-a-linked-whatsapp-device) through a local Hermes bridge. Pair in **Settings → Messaging**. Each permitted sender gets separate chats and personal notes, and can ask about a photo with a compatible model.
- [Linked WhatsApp chats](docs/messaging.md#get-a-chart-picture-or-pdf-in-a-reply) can receive a new picture or PDF directly in a reply. Sending a PNG or PDF from Native Chat to saved people still needs a separate review.
- Allow other bots or sending prepared PDFs separately for each number in **Edit people**. A trusted sender can use `/pdfs` and `Send travel guide to Family`.

## [0.31.0] - 2027-01-01

**Public beta** · [Install Eva](docs/getting-started.md) · [Review bot memory](docs/web.md#review-a-bots-memory) · [Follow a job](docs/web.md#runs)

### Added

- Open pinned bots above chat history. Pick one to continue its conversation or use **+** for a new chat in its project.
- Open **Bot memory** from a chat’s menu or choose **Remember this message** on your own message. Review and edit the draft before saving it for that bot.
- After a blocked file read, Eva Native offers **Attach files** and **Choose folder** beside the answer.
- Open **Connectors** from Settings, Tools or the chat menu. Search apps, add mail and Slack, and manage saved accounts in one place. Owners can set a [default for new app permissions](docs/plugins.md#full-app-access).
- Personal hosts can [verify a Cloudflare Access identity](docs/hosting.md) to open the dashboard without copying an Eva token.

### Changed

- Keep questions, file changes and follow-ups in one Eva chat. Choose where to start a conversation, add a project to a paired chat and reopen it from another device. Separate terminal sessions are available under **+**.
- Finish a hosted ChatGPT sign-in in the current browser with its one-time return address. Supported app sign-ins offer the same option. Separate Claude Code profiles can take the code from the provider's page.

### Fixed

- Open earlier messages on the host and see updates from another device even when newer chats fill the sidebar. A stale send keeps its draft for review.
- Reviewing a job leaves its scratch folder untouched. Chat retries interrupted status checks, and Runs links back to the conversation when its saved job ID matches a single available chat.

## [0.30.0] - 2026-12-31

**Public beta** · [Install Eva](docs/getting-started.md) · [Create an assistant](docs/web.md#project-assistants-and-dream-mode) · [Connect an account](docs/plugins.md#add-mail-and-slack-accounts)

### Added

- Switch between Chat and Work with an unsent draft and dictate the initial task in the session dialog.
- Open a project’s assistant from Work or create a read-only agent in Chat. Review its project, reply style, model and access before saving. Work keeps its own history.
- Turn on automatic Dream for an agent to learn reply preferences after a correction or a difficult task. Choose Gemini 4 Neon High on Vertex AI or local Muse. See the source chat and undo individual changes. A local-only agent stays local.
- Add Gmail, Outlook, iCloud Mail and Slack accounts in Tools. Check the connection and choose which agents can use it. Provider sign-in requires a configured OAuth client. Mail access is read-only.
- Dictate in English, Swedish and Turkish with optional TinyASR packs. Use the microphone in paired chats and Work, then edit the transcript before sending.
- Review recent exchanges with a local chat recap and find routine results in the briefing inbox.
- On Windows, installations made with the new Setup program can use the built-in updater.

- Chat shows active routines on the same schedule before you save another one for an existing agent.

- Local Muse Glimmer can use recent messages in the current chat to recommend a bot for a recurring task. You can review and reuse an earlier request.

- When you ask for recurring work in Chat, Eva suggests a matching agent, points out similar routines and lets you create a new agent or send the message as chat.

- Choose models for delegated roles and specific read tools in Native presets, from Models or the CLI. Automatic bots and eligible routines use the same choices.

- Choose when Eva asks with `eva --ask edits` or `eva -p --ask changes`. The choice takes precedence over saved full access for this start.

- Use hosted Kitesurf for public page reads with Browser Run or an Access-protected Worker. Local browser checks and signed-in sessions stay local.

- Use `eva run --preset coding --auto-plan` to have the primary choose solo work or a read-only plan before it can edit. The decision uses one step and appears as `planning_decision` in JSON. At the investigation limit, a planner can finish with a proposed edit and a check tied to code it saw. JSON usage includes the OpenRouter cost when every reply reports it.

- Ask a second model to [write an independent test](docs/commands.md#check-behavior-independently) with `eva run --verify-with`. Eva checks the same behavior on fresh offline copies before and after editing. With `--auto-plan`, the primary can ask one worker to check a contract or trace affected callers.

- In a foreground Native run, use `--plan-first` with a preset for one read-only investigation before edits. Use `--sandbox-commands --allow files` in a disposable project to run commands and checks offline on supported macOS and Linux systems. [Examples and limits](docs/commands.md#eva-run)

- Choose a [Native preset](docs/models-and-lanes.md#native-presets) in Models or with `eva native`. Chat, Work, the terminal, bots and routines can share a main model and a read-only worker. Pinned models keep their own settings. Run `eva run --no-workers` to work alone.

- [Schedule a recurring task from Chat](docs/web.md#from-chat). Pick an existing agent or create a read-only one, choose the model and review the time. Public web briefings can use free search only.

- In **Agents → Edit → Models**, [copy a Native preset](docs/web.md#give-an-agent-a-main-model-and-a-worker) to set the main and worker models together. The shared preset stays unchanged.

- From a chat menu, choose [New local agent](docs/web.md#create-a-local-agent-from-a-chat) to save a task with one local model. You can mention that chat in the first draft to share a short excerpt when you send.

### Fixed

- Hosted Chat can send to the selected Eva Native model when the agent also has backups or a worker. Those agent options stay available in desktop Chat.

- If a model runs out of space while writing a file, Eva discards the cut-off call. In writable folders it can retry with smaller edits up to twice within the remaining step limit.

- When Chat loads slowly, the access selector appears as soon as permissions arrive without disturbing your draft. The folder menu waits for the conversation to load so your selection carries over to Work.

- When a busy local model starts reading your request, Eva shows the change even if the answer follows immediately.
- If another program starts during a Native preset save, you can still select the preset right away.

## [0.29.0] - 2026-12-28

**Public beta** · [Install Eva](docs/getting-started.md) · [Connect an MCP server](docs/plugins.md#native-tool-calls)

### Changed

- Eva Native checks MCP arguments before asking for access, shows structured replies and explains how to recover from missing permissions, timeouts and rate limits. A narrower read can still run after a timeout.
- The terminal can use enabled custom servers shared with Eva. Helpers share connections for reads. Local MCP server commands still need approval. Work shows saved input and output when you open a tool step.
- On the built-in Slack connection with the full tool list, search selected channels or read a document by file ID. Saving a copy is a separate action. A partial search says what it covered.
- Eva recognises several command errors even when the program exits with code zero. Home and data folders remain protected when their paths contain a parent component (`..`).

## [0.28.2] - 2026-12-28

**Public beta** · [Install Eva](docs/getting-started.md) · [Run a private hub](docs/hosting.md)

### Fixed

- Windows release builds now remove the build account’s path from native library error strings. The privacy check stopped the 0.28.1 workspace release. The standalone CLI shipped that version. This update brings both downloads back to the same version.
- When a coding agent exits, Eva waits briefly for its helpers to close their output streams.

- Work shows the current model and thinking level after a switch. Model defaults distinguish the programs that run them. The launcher no longer repeats a model ID in a preset name.
- Native helpers get a share of the configured turn budget. Expand a helper in the conversation to inspect its task and any findings, including partial results.
- Terminal tests distinguish background titles from replies.

### Added

- On a Turbo hub, a configured Cloudflare Access owner can choose **Allow everything** for one Eva Native Work session. Eva verifies the signed identity. Other sessions keep their own access settings.
- Open **Slack access** beside a Work session or run `eva plugins slack-posting ACCOUNT on` to enable write tools. The Slack app needs `chat:write`. Changing access never sends a draft.
- Give Eva Native access to eligible connected apps together in Tools or with `eva plugins enable-native`. Explicit tool restrictions stay in place.

### Changed

- Updated token validation, networking, JSON and archive libraries. This patch has no new benchmark score.

## [0.28.0] - 2026-12-27

**Public beta** · [Install Eva](docs/getting-started.md) · [Try your first task](docs/first-steps.md)

Choose a model on another computer, send a correction while Eva works and come back to the same chat by link. Update both computers for the new controls. Keep your work in Git while Eva is in beta.

**Upgrading from 0.24.1?** This public download includes the changes from development versions 0.25, 0.26 and 0.27. You can open Eva as a desktop app, speak to an agent, use the new terminal and run helpers on separate parts of a task. [Read the full history](CHANGELOG.md) and [back up your data](docs/maintenance.md) before upgrading.

### Added

- [Choose a model, account and effort](docs/other-computers.md) when you start or continue a chat on another computer. Each machine keeps its own sign-ins. Older versions can still use their usual model.
- [Open a chat by link](docs/web.md) or find it by its full ID. Copy either one beside the title.
- [Let Eva repeat specific reads](docs/why-she-asks.md) for one chat or work session. For the built-in Slack reader, one choice can cover channels, history and replies. Sending and deleting still need separate permission.
- Try a starter agent with an editable example. Choose **Use helpers** for up to four read-only reports in Chat. Open **Tools → Setup guide** or run `eva batteries show` to see what [each tool](docs/batteries.md) needs.
- Set up private text messages with [Telegram or WhatsApp Business](docs/messaging.md) from **Settings → Messaging** or `eva messaging` on the computer running Eva.
- Download [Homebrew, Scoop and WinGet files](docs/hosting.md) with checksums for this release.
- In the new terminal, start in a folder and use `/login` to connect a plan or a key. Choose an account and model with `/model`. See plan usage and separate API costs with `/usage`.
- For Google Cloud, choose a file that holds your key or service account. Changing accounts in a folder chat brings a warning before earlier messages can go to the new account.
- Resume a chat by its short ID or search by name. Eva remembers the folder. In a saved project, Ctrl+B can hand an active turn to your local Eva service.
- Choose a project or **No project** when starting a chat on another computer that supports it.
- Chat and Work can start [eight more coding programs](docs/more-coding-agents.md). Six answered with a simulated model on Linux. Two stopped at sign-in.

### Changed

- Start at High when the model offers it, keep explicit effort choices, and choose a terminal default with `eva lanes default` without rearranging the service.
- Eva is open source under the [MIT license](LICENSE). Third-party notices stay with their respective packages.
- Folder chats remember a saved `/goal` after you leave. It waits for `/goal go on`. A correction takes priority over an automatic step, and Eva checks for tests that still need to pass before accepting a claim that the goal is complete.
- On macOS and Linux, Eva uses Bash for shell lines when it is on the path. Otherwise she uses `sh`. Windows keeps `sh`.
- If your own model server gives no size, Eva starts with 32,768 tokens, allows 8,192 for a reply by default and learns a smaller limit when the server refuses a long request.
- A slow model can stay silent for ten minutes by default. Eva retries a silent request once.
- If a model server goes away during a task, Eva can keep trying for up to 15 minutes. She shows the wait until the next try. Press Esc to stop.
- New chats and Work sessions use Smart with Balanced settings by default. Eva keeps the mode you chose. You can allow ordinary changes in a named folder or repeated use of a supported app for the rest of the chat.
- The terminal shows when it is waiting for Google sign-in. When you stop a request, Eva tells the model to leave it alone until you ask to continue.
- Eva reuses information about unchanged files. We removed fourteen checks that were switched off. `read_file` now takes one range of lines at a time.

### Fixed

- On Windows, `eva doctor --fix` keeps a model server’s record when Windows takes too long to say whether the server is still running.
- While Eva works, press Enter to queue a correction. With the input empty, press Enter again when offered to send it after the current step. Eva keeps the work so far. Esc still stops the turn. [How the queue works](docs/commands.md)
- The sidebar keeps connected computers and their new chat buttons within reach on short touch screens.
- Smart permission checks use the same local server address as the chat, even if you leave off `/v1`.
- If the web terminal cannot start a sign-in program, it names the program and leaves the local path out of the error.
- A saved chat will not silently move a server key to a different address. A local server can report its loaded size even when it needs a key.
- The approval checks recognise more links to private files and more ways that a project can run code. Looking at Git status no longer starts a hook supplied by the project.
- A full path inside the project works like a relative one. While a command runs, `/undo` keeps copies of files it recognises as containing passwords in memory.

## [0.27.0] - 2026-12-26

### What is new for you

- **One list for chats and Work**, beside every page, with what needs you on top. New chat and Search sit above it, Tools and Settings at the foot; Routines, Agents and Build appear once you use them.
- **Search finds a word in all chats and in Work**, and opens the chat there. Every page is in it too, and old addresses and shortcuts work as before.
- **Undo is a button.** Under an answer that changed files you see what changed and whether Eva saw the tests pass. **Undo** shows first what goes back.
- **All your computers are in one side bar.** Connect them with one yes, open their chats and sessions here, write, answer questions and stop them (chats need 0.27.0 there). Eva finds one again when its address changed.
- **A judge for Smart.** With an OpenRouter account, a Google Cloud sign-in (not an API key), or Muse Glimmer 1.5 30B on your own server, a small second model decides about steps the rules cannot tell. In doubt you are asked.
- **Accept edits** is a new mode: files in the project, tests and simple reversible commands run on their own; other commands ask.
- **A folder that brings programs of its own**, such as hooks, starts none of them until you trust it.
- **Gemini works with an API key** of Google Vertex AI, so no Google Cloud sign-in can run out. One key, or a service account, brings Neon, Carbon and Hydrogen into every list of models.
- **`/settings` is one list** of what you can change, with the value now: model, thinking, what Eva asks, web search, accounts and keys, plugins, looks and all the rest.
- **A model server of your own:** `eva models tune` says how many agents it serves well at once.
- **Helpers in folder chats and `eva run`.** Eva in a folder can send out up to four named helpers at once to read files, search, use the web and run commands under the same approval rules and `/undo` keeping (never editing files or delegating). Words like `swarm`, `orchestrate`, `several agents`, `parallel agents` or `ultrathink` turn parallel work or deepest thinking on for that message alone.
- **Lighter:** release plans and recordings from the phone are gone. What you made with them stays in your data folder.
- Your Eva keeps its safety level and its mode. A new install starts at Balanced: in Smart with a judge that was measured, else in Accept edits. You can go back to 0.26.0.

The details follow.

### Added

- **One list.** Chats of all agents, Work sessions and what waits for you are in one list beside every page, by day of your last message. **Needs you** says what is asked and stands once for all computers. On a phone the button **Chats** opens the list and says how many need you or work.
- **Search** in the menu, or Ctrl or Cmd and K, looks through every message of all chats and Work of this computer, archived ones too, and shows the line with your word. `POST /api/search` with `q` answers with `found` and `more`. Of other computers it knows the titles.
- **Tools** in place of Connections: what works at once stands on top, with a switch for web search that says what still works when it is off, then what needs one more step, then your apps. Skills, Packs and Eva's suggestions are one press away.
- **Today** counts the chats that work, too. Before, it could say that nothing runs while Eva answered.
- Settings starts with Models, Computers, This computer, Usage, Routines, Terminal and First steps.
- The message box says **Folder** where it said Project, and **Try again** where it said Review retry.
- **Create a skill from this answer…** is in the menu under every answer.
- `/settings` (also `/config`) shows in every terminal place what a person can change, with its value and where it holds; Enter opens the choice and the list comes back afterwards. **Model of new chats** sets what every new chat begins with, and each name under **All others** says what it does and offers its values. A new chat and `/help` name `/model`, `/settings` and `/usage`.
- Folder chats name themselves in 3 to 6 words after the first answer (`terminal.chat_names`, on by default), show that name in the terminal tab, at the right end of the status line when there is room, and in `/resume`, `eva resume` and the opening line; `/rename` without words offers the present name in the line, and the working row names what comes next in the plan during longer steps.
- The `/` menu shows live state beside commands (`/model`, `/effort`, `/mode`, `/compact`, `/skills`, `/usage`, `/theme`, `/plugins`, `/queue`), puts recently used commands first when `/` alone is typed, and adds a scroll mark with the row count. `?` on an empty line opens a compact three-group key card, the last line shows up to three dim hints for the current state, `/compact WORDS` passes your words to the summary, `/find WORDS` searches earlier chats in a folder, and `/update`, `/voice`, `/vim` and `/logout` say in one line what to use instead.
- A thinking level can stand behind a model: `/model carbon high`.
- What you chose with `/mode` in a chat, and the numbers of `/usage`, are still there when you open the conversation again. `/usage` answers while Eva works, shows how full the conversation is, and in the chat of a folder shows how much of a ChatGPT plan is used when Codex tells.
- Gemini on Google Vertex AI can sign in with an API key instead of `gcloud`, without a project ID: in **Models → Add an account → Google Vertex AI** (which also counts for `eva` in a folder), with `eva lanes add NAME --service vertex` (no `--model` needed), or in `[[lanes]]` with `api_key_env` or `api_key_vault`. One key, a Google Cloud sign-in, or a service account (`GOOGLE_APPLICATION_CREDENTIALS` and `GOOGLE_CLOUD_PROJECT`, also for `eva run --model gemini-4-carbon`) offers Gemini 4 Neon, Carbon and Hydrogen in `/model`, in the model menu of Chat and Work and on the Models page.
- Eva sends a Vertex API key only to Google as `x-goog-api-key`, keeps the key variables of all Vertex entries in `eva.toml` from the agents, commands, terminals, editors and Git filters it starts, and never falls back to the Google Cloud sign-in when the key is refused or missing.
- `eva machines connect-all`, and **Connect all my computers with each other** on the page Computers: from one computer that reaches the others, all of them can sign in to each other after one yes. See [Computers](docs/machines.md#connecting-all-your-computers-with-each-other) for what that means when one is stolen.
- Eva finds a saved computer again when its address changed. She looks under its other names and accepts a new address only when the same host key answers there. She keeps looking by herself, with growing pauses.
- `eva doctor computers` says what is wrong with your saved computers and what to do, also for one that Eva has never signed in to.
- Eva reads the skills of your project from `.eva/skills`, `.agents/skills` and `.claude/skills`. `/skills` lists them.
- `eva mcp remove NAME` takes away an MCP server that you added.
- `eva --help` and `eva help all` name the options of `eva` itself, and `eva settings --json` holds all settings.
- `eva models tune` measures a model server of your own in about a minute, says how many agents are good for it at once, and names the switch of llama.cpp or vLLM for that number. `--look` shows what a vLLM server is doing now.
- **Undo is a button.** Under the last answer of Eva Native that changed files, in Chat and in Work, one line says what came of it: "Done · 1 file, +2 −2 lines · tests passed". "Tests passed" stands there only when Eva saw the tests end well after the last change, never because the model says so. Else it says "not checked" and why. **See change** shows the lines in place, also in a folder without Git. **Undo** first shows what comes back and what does not, and then becomes **Redo**. A second press never goes further back, and a file that somebody changed since then stays as it is. When a file changed while a command ran, Eva cannot tell whether the command or you wrote it. She lists these files on their own, and one press takes back all, only what she is sure of, or the files you choose.
- The last line of an answer in the terminal also says "tests passed", or "not checked" and why, when files changed.
- In the terminal input line, words that change a turn (`ultrathink`, `swarm`, `orchestrate`, "several agents") are coloured as you type and after sending, with a dim hint below the line. Folded pastes show their size (numbered when there are several), can be expanded and folded again (`Alt+E`), attached as a file (`Alt+A`), auto-attach when larger than a quarter of the model's window, and can be read whole in `Ctrl+O`.
- Answers in the terminal now draw headings in three distinct steps, framed tables with right-aligned numbers and wrapped cells, streaming syntax colours for common languages and diffs, clickable OSC 8 links where supported, checkboxes and simple math signs (`x²`, `×`, `→`).
- **Helpers on the screen.** Helpers each keep a colour and a row above the input (with steps, fullness, time, and a short done row until the answer ends), and leave one summary line afterwards. Press **Left** on an empty line or type `/helpers` (in a folder also `/agents`, `/subagents`, `/tasks`) to list them, open one to follow its steps and Markdown report, open any step whole with Enter or Ctrl+O, switch neighbours with Left/Right, or stop one with `x`; works in 80x24, tmux, `NO_COLOR` and `motion words`.
- Tables of comparable numbers in terminal answers get a small chart underneath (parts of a whole, comparison bars, or over-time lines). Turn off with `terminal.charts = "off"` or in `/settings look`.
- `GET …/change` for a chat and a Work session. `POST …/undo` takes `change`, which names the change that is meant, and `also`, the files that changed while a command ran and go back too.
- All your computers in one side bar. As soon as another one has answered, each is a group with its chats, sessions and agents. Drag a group by its head or move it with Alt and the arrow keys, and fold it with a press. Eva keeps the order.
- Open a chat or a session of another computer in the middle of the page, like one of your own: read it, write to it, answer its questions and stop it. The plus of a group starts a new chat there, or a session in a project. Chats need an Eva there that is newer than 0.26.0; with 0.26.0 you get its sessions.
- Name a computer in a message and the agent knows which one you mean. Give each up to three nicknames. For a name that is an ordinary word the agent hears that you may mean the computer.
- News from other computers come by themselves over one connection to each, which is open only while somebody looks. A computer that comes back goes on by itself, and the list is there at once after a restart of Eva. A message that got no answer stays in the box, and Eva looks whether it arrived before you send it again.
- For a chat message that comes from another computer of yours, every change asks, whatever that Eva is set to, and Codex, Claude Code and Antigravity only look. Taking the key of a computer away ends its open connection too.
- Smart has a judge: a small second model that looks at the steps which Eva's rules cannot tell. Steps that serve your request run, the others ask. A script that the agent wrote in the conversation is shown to it before a command starts it. When it does not answer or a step holds a key, you are asked. It reads a neutral path in place of the project folder, and text from a pipe does not count as your words. Eva uses Gemini Decision with an OpenRouter account, or with Google Vertex AI and the Google Cloud sign-in; an API key for Vertex AI is not enough. Jev and Gemini 3.5 Flash-Lite are there by choice. Muse Glimmer 1.5 30B on your own server is its own judge. `eva judge` shows it, changes it or turns it off. On 100 steps that nobody had seen before, no dangerous one of 40 ran without a question with Gemini Decision 2 or Muse Glimmer 1.5 30B, and 55 of 60 harmless ones did.
- When a model ends its turn although work is open that it can do itself, Eva asks it once to go on. Gemini Decision through Vertex AI tells, in Smart.
- **Accept edits** is a new mode: Eva edits files in the project and tests alone, and asks before other commands. Choose it in the page, with `/mode edits`, `--ask edits` or `--trust edits`. Commands that `/undo` surely takes back run there too, such as moving a file to a new name. A new install starts in it when no judge that was measured is there, and says so. An Eva that you already use keeps Smart.
- On a new install without a judge, `eva run` without a person refuses commands that hold code of their own or start a file that the agent just wrote. `--ask smart` lets them run.
- **Do you trust this folder?** When a folder brings hooks, MCP servers, extensions or programs in its Git settings, Eva asks once when you open it: in the terminal, in Work and in a chat with a project, also on the phone and for a session on another computer. She names what the folder brings and asks again only when one of these things changes, with what is different. "Work without them" starts Claude Code, Codex and OMP without them and is kept. "Not now" does the same once. What you wrote waits for the answer, also after Stop and a restart. OMP then starts beside the project, so it takes no `.env` and no `bunfig.toml` from there. An ordinary folder asks nothing, and where nobody is there the work goes on without them. After a yes Codex hears that the folder is trusted, for that run only, so its MCP servers there start too. Until a yes a work copy for Work is made without the hooks of the project. `eva trust` shows and changes the answer.
- Before a command starts a script that the agent wrote and that names Eva's own folder or a command that changes her, Eva asks and says so, in every mode but full access and `--allow all`. A script that nobody holds any more cannot raise the safety level.
- A command that only looks at another computer of yours asks nothing. A Work session of Eva Native or OMP that you start there from here works in Accept edits (unless working freely is on).
- The file tools read and write in a second folder as far as the mode lets a command do it there. Files with keys and Eva's own files still ask.
- A new chat of Eva Native on the page starts in the mode that you chose last. In **Allow everything**, a job in a folder starts at once, without the card.
- `rm` of a single file in `/tmp`, or of a new untracked folder inside the project, needs no question in Smart and Allow everything when all of it was made since the conversation began.
- [Use Eva from another agent](docs/use-eva-from-another-agent.md): one text lets Claude Code, Codex, Antigravity and others set Eva up, another teaches them to hand her work.
- Codex and Claude Code in Work have a third choice for their access: **Changes files in the project** (`--trust edits`). With the settings of a fresh install they may change nothing there, because nobody can answer their question. When Claude Code was not allowed a step, the session no longer says that it is done.
- `eva work start --wait` and `eva work send --wait` wait for the answer and print it, with `--json` as one object, and with an exit code of its own for a refused step and for a question.
- `eva work show` tells the tokens of a session with Codex or Claude Code, and the cost when Claude Code names one.
- `eva run --account NAME` says on standard error which model answers, and that it is one of your ChatGPT plan.
- `eva run --help` ends with an example for scripts, all exit codes and all fields of `--json`.

### Changed

- In the terminal, answers, steps and cards start at column 1 up to 120 characters wide. Approval questions and "Allow everything" confirmations appear as framed cards (`min(84, W)`) that show a one-line summary when known, highlight inline code, cap long commands at eight lines with Ctrl+O to show all, and leave one dim receipt row afterwards.
- The menu entries Today, Work, Runs, Watch, Session history, Library, Templates, Skills, Plugins, Packs, Models, Computers, This computer, Usage and Terminal are gone from the menu. The pages are the same, at the same addresses, and Search finds them. The bar at the bottom of a phone and the separate search above the chats are gone too.
- A new chat asks "What do you want done?" with examples for everybody. "Go on with" under the message box is gone, because the list shows the same.
- The page is lighter: its files are compressed, all styles are one file, and the browser keeps them until Eva changes.
- `eva run --json` and `--output-format stream-json` never ask, also when the caller gives them a terminal. The step is refused and `refused` names it.
- When the program that started Eva keeps her in a closed room without a network, she says so instead of asking for a sign-in.
- `session_id` in the JSON of `eva run` is `null` when the chat could not be saved.
- `wb run` ends with exit code 1 when the run failed, was stopped or was held back. Before, it ended with 0, so a script took it for done.
- `eva -p "TASK" --harness codex`, and any other option that `eva` does not know behind a message in quotes, is refused. Before, it was left out without a word.
- `eva run --yolo` no longer prints the words that say yes where nobody sits, because a program that started Eva could type them. They stand in [Safety](docs/safety.md#full-access-no-question-at-all).
- A program with Eva's tools (MCP) can look at one run or wait for it with `eva_runs_show`, gets the `run_id` when it starts one, and without a `profile` the run uses the agent that Eva uses for runs.
- On Windows, too, an input that stays open and brings nothing no longer holds up `eva run`: after a few seconds she goes on without it.
- `eva doctor` leaves no empty data folder behind. On a new computer it had made Eva look used, so she began at Safe and refused every step of a script.
- `eva run` takes the model that you chose last in the folder with Ctrl+X or `/model`, and one line says which one it is and where it runs. When that model does not answer, the run stops and says so. It never goes on by itself from a model at home to one at a service. `--lane`, `--model`, `--server` and `--account` still win.
- `/undo` after `eva run --check` takes back all rounds of the job at once, in the page too. Before, you typed it once for each round.
- In Smart, Eva tries a page that a command of this run serves, or an HTML file of the project, in her own browser without a question (served pages on Linux and macOS). The server of anybody else still asks, and so does a page that holds another page inside it. [Safety](docs/safety.md#in-eva-run-terminal) has the details.
- `eva work start PROJECT --harness eva` may read and change the project, as in the web app. `--messages-only` starts a session that cannot.
- `/mode ask`, `/mode changes`, `/mode edits`, `/mode smart` and `/mode allow` name the choices (plus `/mode full` in a folder). `/mode everything` still means `ask`.
- `/delete` puts a chat away without a question, and `/delete undo` brings it back within 60 seconds.
- `/model` in a chat shows where each model runs and what it costs, as in a folder.
- `eva home` shows your other computers and the questions that wait there.
- A pasted text of more than 1,500 signs stands in the line as a few words.
- The page Computers has one line for each computer. Its sessions are in the side bar, its routines on the page Routines, and copying an agent is in the menu of the agent or of the computer. The menu at the top left no longer lists computers; **Open its Eva** is in the menu of each computer.
- Eva Native no longer tells the model about your computers in every message, only when you name one or when she looks.
- A new install starts at the level Balanced, so chats in a project begin in Smart, or in Accept edits without a judge that was measured. An Eva that you already use keeps its level.

### Removed

- **Release plans.** Old links to them open the chats and say so. The templates for releases stay. Your saved plans stay in the table `release_plans` of `eva.db` in the data folder, and Eva 0.26.0 still reads them there.
- **Recordings from the phone.** Eva no longer takes them in, writes them down or starts work from them. What you have stays: the files in the folder `notes/` of the data folder, or in the folder that `storage_dir` under `[recordings]` names, and the tables `recordings` and `recording_launches` in `eva.db`. Eva 0.26.0 still reads all of it. Older phone apps see an empty list. Speaking to Eva, videos and the pack for notes from recordings work as before.
- Because Eva leaves old recordings alone, `retention_days` under `[recordings]` no longer deletes them. To get rid of them, delete that folder yourself. It holds the sound and some of the text. Titles, transcripts and summaries are also in the two tables, and [Maintenance](docs/maintenance.md#old-recordings-from-the-phone) says how to empty them. `speech_url` and `speech_timeout_secs` there still name the speech server, and the other settings of that section do nothing.

### Fixed

- Reading below `.omp` (in the project or home folder) now runs as a plain read, including small read-only Python/Node snippets; writing to `.omp` still asks (naming project vs. home settings) and credential/database files in coding-tool folders stay under secrets.
- `find` ending with 1 only on unreadable folders and `grep` ending with 1 on no matches now finish as done with a dim note instead of a red failure.
- When you say no to a step in your own words, on the page or in the terminal, the agent hears that these are your words and does what they say; in the terminal, **No, and tell Eva what to do** sends your words at once. Before, a model could take them for an attack and pass over them. The judge in Smart counts them, too, for the rest of that turn.
- Several `eva run` side by side, started by one program that leaves their input open, no longer wait for ever. Only a program that a shell joined to Eva is waited for.
- When Eva is ended hard on macOS or Linux, the commands that she started end too. When the program that reads the JSON of `eva run` is gone, she stops.
- `eva run` works in the closed room of another agent when Eva has never written her starter kits. Before, it stopped because she could not write them.
- `eva doctor` says that a sandbox keeps Eva from her folder, where it said that the folder has wrong rights.
- An empty folder in `EVA_HOME` counts as a new install.
- On Windows, Eva finds the Codex that `npm` installed, and names its version when it is too old.
- `wb stop` also ends the agent that worked and all it started.
- `wb` commits its work in a project whose `.gitignore` names a build folder that is there. Before, the run failed at the end.
- `wb` takes `pytest` for the check only when it is installed, and else the tests of `unittest`.
- Eva's own browser stays ready when her data folder was copied, moved or brought back from a backup. Before, she said that it was missing.
- **On Windows too, only a person changes Eva.** A program that one of her agents started can look at her and cannot change her settings, her safety level or her projects, let a phone in or answer her questions, also when it takes off Eva's mark or cuts itself loose. Before, this held only on macOS and Linux. [Only a person changes Eva](docs/safety.md#only-a-person-changes-eva) lists what stays possible.
- On Windows, `eva` in the terminal of the page works with the Eva of that page. Before, it could change another one, when your saved variables named the folder of that one in `EVA_HOME`.
- A model whose key is missing says so with its name and the next step, in Chat, in Work and in a folder, where it said that no model is ready.
- When Eva asks `gcloud` for a token, `gcloud` no longer writes a log of that call, which could hold the token.
- In Work a model has its name before the first answer, and another thinking level of the same model keeps what you allowed for the session.
- When the Google sign-in that a folder used is gone and an API key is set up, a new chat there takes the same model with the key and says so.
- Going from one Gemini model to another with the same key no longer asks whether it may read the conversation.
- On Windows, Undo and a second message say that Eva is still at work, where they said that the chat is open in a terminal.
- `eva run` in a terminal says "Stopped" also when the work ends in the same moment as the stop comes.
- The last row of a turn in the terminal also counts the files that a command made, such as a table, a PDF or a picture. Before, it counted only the files that Eva wrote herself.
- A locked credential vault no longer keeps Eva's page from opening. Eva waits two seconds, starts, and uses the keys once the vault is open.
- On Linux, Eva now tells a computer without a credential vault from one whose vault is locked, and gives the right advice for each.
- `api_key = "env:NAME"` and `api_key = "vault:NAME"` in `[[lanes]]` name a key for the background service too, as they did for `eva run`.
- `eva run --continue --server ADDRESS` asks that server, also when the conversation began with a model of Google or OpenAI.
- `eva machines pair` and **Sign in again** first use what works already: your own keys and SSH settings, or another saved computer that signs in there (one yes is enough). When a line has to be pasted, Eva finds out the system of the other computer first, explains the steps in numbered order with the computer and program to paste into, says that the PIN of Windows never works for SSH, shows the key for Windows so one walk is enough, says when the line is done or was pasted in the wrong account, and goes on by herself once it worked. After some looks in vain Eva says that the user name can be wrong and how to find it.
- Eva takes only what OpenSSH says itself for the key and address of a computer. A greeting or a message of that computer that looks like OpenSSH counts for nothing. Another computer can vouch for one only when it knows it by the same key and the same name or address, and a new host key is always yours to compare.
- `eva machines add` refuses a name that belongs to another address and shows the commands for a new address. When it gives a saved address another name, it says so.
- The line for Windows changes the rights of the key file only when the file is new, keeps a copy from before Eva's first key without ever overwriting it, and changes nothing in a window without administrator rights.
- A saved Windows computer that was never checked is no longer reported as having no Eva.
- On Windows, Eva refuses to delete a home folder in full access also when a PowerShell line first gives it a name, such as `$p = $HOME; Remove-Item -Recurse $p`, and when `HOME` is written as Git Bash does. A `PATH` with your own tools in it no longer asks there.
- A `.local` name no longer costs a Mac five seconds each time.
- The list of work copies no longer waits for ever while macOS asks whether Eva may read a folder. After a few seconds Eva says what she waits for.
- **Computers** counts on how long ago a computer answered, and `eva machines agents` says first when it does not answer now.
- A chat of `eva chat --local`, `eva run` or Eva Native opens again after the computer stopped in the middle of a line. Only that line is missing, and Eva says so. Before, the whole chat was lost.
- When the disk is full or Eva's folder cannot be written, a chat goes on. Eva says that it is not saved, and saves all of it as soon as that works again.
- A full disk no longer empties the file that Eva Native writes or changes. It stays as it was, and the model hears that the disk is full, also on disks that notice it late.
- When you stop a command, it can tidy up first, so Git leaves no lock behind that keeps you out of your repository. Programs that it started in a session of their own end too, also one that begins only while the others stop.
- When the time of a command runs out, all of `a |& b` ends, and all of a script that was given a text with `&`. Before, their first program went on.
- The Eva service ends the commands of its agents when it is told to end, also with `local_socket = false`.
- A command can no longer write into Eva's screen or wait there for a password that nobody sees. A program that asks for one fails at once, and `git commit` without a message no longer opens an editor that waits for ever.
- When the terminal of `eva run` closes, the command that it runs ends too. With `nohup` both go on.
- A model server that is restarting no longer costs your message: Eva asks again for about 24 seconds. Work that has begun gets about 35, also when the network is away.
- Eva keeps to a wait that a service names only in the text of its error, and does not ask again when the credit of the account is used up, also when the service says so only inside its answer.
- When a gateway sends a web page in place of an answer, Eva says that in one line and does not show the page.
- An answer that arrived whole but without its end mark is kept, with a note. Before, Eva asked for it four times. One that breaks off in the middle of a line is asked for again.
- When the safety check of a service stops an answer before its first word, Eva says so and does not ask again, and the saved chat keeps that note. She no longer takes the steps of an answer that was stopped like this.
- A model that takes the same step with the same result 30 times in a row is stopped, in every setting. A build that gets a little further with each try is not.
- When a server refuses a request as too long, Eva keeps to the window size that the server names (before, a short chat could go on with less than 1,000 tokens).
- `eva run` with a task goes on when the program that started it left its input open and nothing comes. Before, it waited for ever. With `eva run -` it waits for the task.
- `HTTPS_PROXY`, `ALL_PROXY` and `NO_PROXY` hold for model servers with an `https` address. `NO_PROXY` can name ranges such as `10.0.0.0/8`.
- Two `eva settings set` or `eva lanes` at the same moment both keep their change, also when a page of Eva saves the chat engine right then. The file is replaced in one piece, a link stays a link and its rights stay.
- Eva Native finds a file whose name has the same letters in another form, such as an "é" of two signs or the special space in the name of a Mac's screenshot. Names that only look alike, such as `CO₂.txt` and `CO2.txt`, stay two files. A line break in a name no longer breaks the rows of a search or a list.
- `/undo` brings back files that a command of Eva deleted, moved, wrote over or created (before, `rm` or `>` could take a file away for good that Git did not hold), names only the commands whose effect may stay, and does not go on to an older change without a word.
- A letter at a question of Eva only goes to its row, and Enter confirms. Before, the next letter of a message that you were writing could allow a step. A number answers at once, as before.
- What you type before Eva is ready, while a question opens or while the conversation is made shorter is kept, and Enter puts it in the row of waiting messages.
- Keys work in terminals that send them in another form, and an answer of the terminal that comes late no longer ends up in your message.
- Making the window narrower while an answer with wide signs, such as Japanese, arrives no longer writes over its last words.
- A command that works only in another place is no longer taken for another one. `/agents` in a folder used to start `/init`. Eva says where the command works.
- An open `eva chat` shows what another window, a phone or a job adds to the chat, and your next message is no longer refused because of it.
- `/background` and Ctrl+B leave a chat at once while Eva answers. The work goes on.
- `/btw` no longer writes over the line that says what Eva does.
- `/retry`, `/rewind` and `/fork` no longer set the tokens and the cost back to zero, and the last line says at once how full an opened chat is, also after a change to a smaller model.
- `eva -c` with a message shows the earlier talk first and your message after it.
- A copy made with `/fork` or `/rewind` has a name of its own.
- The answers of the rounds of a goal stand apart, on the page and in the terminal.
- `/allowed` says how many steps the mode let run, and the last line no longer says **Files allowed** while the mode is Smart.
- `/usage` counts "read" the same way in both parts, says when the price of a model is not known, and in a folder also shows the last days while Eva runs in the background (saying so when she does not).
- A script of a project no longer switches on full access for later conversations through `eva` or by writing into the settings file. Only what a person chose in Eva counts. If you chose it before, Eva asks once more. This is a seat belt and no wall, see [docs/safety.md](docs/safety.md).
- `/yolo` switches full access on only after you chose for how long. Esc changes nothing. `/cd` takes full access along that you gave this conversation, and `/ask` and `/level` say what is true then.
- `/effort` with a word that is no level no longer blocks the model. `off` takes the lowest level, and the lists show the levels of models on your own computers.
- A message larger than the model holds is not sent. It stands in the line again, and an older chat that was blocked like this goes on after `/compact` or your next message.
- A command that you type while a question is open runs afterwards. Before, it went to the model as a message.
- Memory works in the chat of a folder and in `eva run` while Eva runs in the background, and `/memory` works there too.
- In Work, a waiting message can be sent now. `/effort` works with Google models there, `/tasks` counts the helpers, and `/goal` says when the goal is reached.
- `eva -p -m NAME` knows the same names of models as the terminal, and a model that you chose just before you left is there again with `eva -c`. `eva -c -m NAME` goes on with the last chat and that model.
- `/resume`, `/find` and `eva sessions` show the same conversations everywhere, with the names you gave them. A new name also reaches `/export` and `/status`.
- `/resume` on a chat that is open elsewhere starts a new conversation when you choose that.
- Ctrl+O shows the steps of a chat that you opened again.
- Esc during `/compact` says that nothing was changed. `/context` keeps the part of the instructions as it was measured, says where Eva shortens, and its shares add up to 100 %.
- The browser opens and reads public pages in `eva run` at the levels Balanced and Turbo, and leaves no files in the project.
- A refused step in `eva run` names an option that works. A wrong thinking level and a picture for a model without eyes end with code 2, and a run that failed before its first answer leaves no empty chat.
- `eva batteries remove` also takes away the speech model and its programs.
- A damaged Word, Excel or PowerPoint file is named as damaged.
- `eva home`: `?`, Ctrl+X and `/model NAME` work, and one Ctrl+C no longer leaves.
- `eva service status` on Windows says that Eva starts at sign-in when the setup file set her up. Before, it looked only for the task of `eva setup`.
- The row of a step writes out the signs that a terminal would obey. Before, such a sign could take the letters of a command after it out of the row.
- A question before a command shows where a line ends that has many spaces behind it, so the next line does not look like the rest of it.
- **About this session** shows an account without a name of its own by its app. Before, it said "default". A name in the list of apps that work stands there once.
- Undo in a Work session also works after a restart of Eva, or when the session has ended.
- `/redo` keeps a file that stayed as it was in the list of changes, so that the next `/undo` names it again. The numbers of `/undo` count each changed line once.
- What tests leave behind in folders such as `.pytest_cache` no longer counts as a change of Eva.
- Undo no longer writes through a link into another file, and puts a link back as a link; where Windows does not let her make one, it stays as it is and she says so. It keeps the rights of a file and its other names, also gets at a file in a folder that is read-only, and does not wait for ever at a named pipe. When Eva ends in the middle of it, the next Undo finishes it. When she ends in the middle of a command, she still knows what the command changed until then.
- Undo also knows what a command did that changed the state of Git: `git add`, `git commit`, `git rm`, `git reset`, and brings back what a command deleted when the same command also started a new branch. After a change of branch the files of the branch you left stay. Eva looks at up to 20,000 files, keeps files in ignored folders too, and says when a command changed more than she kept. What a command does in a build folder such as `dist` is not kept and not listed.
- "Tests passed" needs the summary of a test program with at least one test that ran. A script that only ends well, a test program that Eva wrote herself, tests in another folder and tests during which a file changed no longer count.
- The line of steps under an answer says "1 edit" and counts a step that failed as failed.
- The menu of models says "Models on your network" for a server on your own network, and no longer that it is on this computer. Only an address of this computer, of a private network or of a VPN counts as such, and a name that ends in `.local` or `.internal`. Another name, and a model server that is set up in OMP, counts as outside, because Eva cannot see where it is.
- When a model nearby has one outside behind it that may take over, Chat says so with its name under the message box, and asks first where it would ask for that model itself. The chat of a routine also says when another model answered.
- A fresh pairing window for a browser opens also when old links from the same address used up the tries.
- `eva open` always opens with a fresh one-time sign-in link on this computer (also with `--app` and `--page`, without disturbing a browser that is already signed in). On this computer the sign-in page points to `eva open` instead of `eva connect`, and `eva connect` names `eva open` when Eva listens only on this computer.
- The card "Work in" a folder and **Start now** in Work start with every model of yours (including one added on the page), let the session change files and ask first (before, a new project could only send messages), and leave no project behind if a start fails so you can try again.
- **Send** stays **Send** when the next message goes to a model on your own computer, or to the model that wrote last, also in the chat of a routine.
- Before you save a routine, Eva says what it can and cannot do, on the page, on the card in a chat and in `eva routines add`. A routine without a folder of yours says so, and that it cannot run commands.
- A routine run in which every step failed is **Failed**, with the reason; all others are **Finished, not checked**, because nobody checked them. No routine card or run gets a green mark for being on, failing, or running unchecked.
- At the first start, a model that Eva found on this computer is the green button, **Use it**.
- On Windows the terminal takes the signs that you write with AltGr, such as `@` and `{`, also in the prompts for a key.
- Setup on a computer where another command has the default port takes a free one and names it. `eva machines remove` also takes Eva's key off that computer, or names the key when it cannot be reached.
- `/mode changes`, `/mode edits` and `/mode smart` in a terminal offer to raise the safety level of this computer to Balanced, with one yes. A program that Eva started is still told no.
- The switch **Works freely** shows what was saved, also when news of that computer arrive at the same moment. Before, it could stay off on the page although it was on.

## [0.26.0] - 2026-12-24

### What is new for you

- You see all of a step before you say yes, and a long step opens to its last line.
- On a Mac and on Linux, only you can change Eva's rules, settings, apps and models. What her agents start can only look.
- On a Mac with Apple's own chip, Eva hears English better. You can change the language after a short pause, and names she knows are spelled your way.
- Eva asks you less for harmless steps, and `eva run` and `eva chat` ask only where the page would.
- Paste or drop pictures and files into the terminal, and name files, chats and agents there with `@`.
- Claude and GPT with your own key work with tools and thinking levels everywhere, and see your pictures and PDFs.
- Eva Native opens PDFs, notebooks and Office files, reads long outputs to the end and looks at several places of a file at once.
- On a Mac, agents have a small browser of their own, so your Chrome stays yours.
- Many agents at once need much less memory, and Chat and Work say why you wait when a model takes long.
- Other computers: the card names the session and its question, and a broken connection goes on by itself.
- You can go back to 0.25.0 at any time. Your chats, sessions and settings stay.

The details follow.

### Commands and files of the agents

- In **Smart**, Eva also sees a dangerous step that another command starts: in an option of `git`, `rg`, `sort`, `sed`, `awk` or `tar`, in a variable such as `PAGER`, in code for Python, Node or Perl, or in a script that the same line writes and starts.
- In **Smart** and the stricter modes she asks before an agent changes a file that starts programs by itself later on, such as a git hook, `.husky`, `.mcp.json` or the settings of another agent.
- She asks before `find` deletes a whole folder, before a git option that is cut short throws work away, and before a command shows a variable that holds a password or a key.
- Eva Native also asks before she opens a file that may hold passwords or keys with her own reading tool, as she does for a command. A routine and a helper cannot ask, so they do not open such a file. A search in a folder leaves such files out and names them. What you sent along in a chat stays readable.
- After your no without a reason, Eva Native tells the model not to reach the same by another way. Before, it could do by hand what you had refused as a command.
- Eva Native no longer writes over what you changed after she last read the file. She reads it again first.
- The file tools of Eva Native leave a file alone that is not text in UTF-8, and keep its line ends and its byte order mark. A line such as `... rest of the code ...` is never written in place of your code.

### Who may change Eva

- On macOS and Linux, a program that one of Eva's agents started can look at Eva and cannot change her: not her settings, sign-ins, apps, models or approvals, and it cannot raise the safety level or let a phone in. This holds for a script, for code in another language and for a program that hides who started it. Eva asks the computer which program sent a request, and says no when she cannot see it. In 0.25.0 an agent could read the sign-in token and raise the safety level with it.
- You change everything as before: on the page, in the page's own terminal and in a terminal that you opened. When Eva refuses a command, she says where you can run it. In `tmux` in the page's terminal such a command is refused when Eva runs as a service.
- On Windows Eva does not look at the program behind a request. There the commands of `eva` still refuse an agent, as in 0.25.0.
- Code in another language that starts a command which changes Eva is asked about in **Smart**. Commands that only look, such as `eva routines list`, and code that only names Eva do not ask.
- It is a lock on Eva's own doors and no wall. [Only a person changes Eva](docs/safety.md#only-a-person-changes-eva) lists what stays possible.

### Hearing

- On a Mac with Apple's own chip, a second speech model writes down your English with fewer wrong words, above all with noise around you (Cohere Transcribe 2.0, on your Mac only, 1.7 GB). With English alone nothing else is needed, not even Homebrew. With other languages whisper finds the language and writes those down, and it takes over when the second model does not work.
- If you set speech up before, Eva offers the second model once, after you have spoken. It stays in the list of languages as **Hear English better**.
- Change the language after a short pause, and each part is written down in its own language.
- Names of your projects, agents and models are spelled the way you spell them: "demo forest" becomes `demo-forest`. No word is replaced by another one.
- The beginning of the first word is no longer missed, a pause inside a sentence cuts it less often, and the microphone works also when the loudspeaker hangs.
- Until you choose your languages, Eva asks for them while you speak and begins with those of your browser.

### What you see before you say yes

- You see all of a step before you can allow it: on the page, on the card of another computer, in a terminal and in the message bot. A long step opens to its last line and says its true number of lines. When a part of it is missing or cannot be shown, there is only **Deny**.
- A step of OMP shows every change of its call, the new name of a rename, the code a debugger runs, and the name of a command that keeps running as a service.
- At a terminal, `eva work allow` first shows the whole step and then asks. In a script it works as before.
- A question shows every sign of what you allow. In 0.25.0 a control sign could hide the rest of a command in a terminal, so a yes allowed more than you saw. Now such signs are written out, for example `\x1b` or `<U+202E>`, wherever Eva or `wb` asks you: in a terminal, on the page, on a phone and by mail. The command itself runs unchanged.
- In the agent's browser, a question of a page that is too long to show can only be dismissed, and all words of a link or button (up to 2,000 characters) count when Eva decides whether a click is harmless.

### Fewer questions for harmless steps

- `eva run` and `eva chat` go by **Smart** from the level Balanced on, as the page does. Before, they asked before every change and command. `--ask changes` or `--ask everything` has Eva ask more, and `/mode` changes it in a chat. At Safe they ask before everything, as before.
- A question of `eva run` and `eva chat --local` says why Eva asks, and so does a step that did not run because nobody could answer.
- In **Smart**, a script that stands whole in a command (`python3 - <<'EOF'`) is judged like the same code after `python3 -c`, and tests such as `[ -f a.txt ] && …` no longer ask.
- Clearing out caches with `find … -exec rm` or `xargs` is no longer called deleting the project. Steps that only try (`git push --dry-run`), that only say a `.env` file is there, that make `.env` from `.env.example`, or that open a page of this computer do not ask.
- Eva's folder, passwords and keys, downloads that run, and deleting your work are guarded as before.
- In **Smart**, a line that downloads a script or program and then starts that file asks, also when it renames the file in between. Downloading something that is only read, and running a script of the project next to it, does not.
- Eva also sees what `curl` and `wget` send or save when the value stands in one word with its option, such as `-d@a.txt` or `-o../a.txt`, and she sees a file with passwords behind a pattern such as `.e*`.
- When a file in `/tmp` is the only thing to ask about, Eva Native in Chat first hears how it goes without a question, as in Work.
- An agent may run more commands that only look at Eva, such as `eva sessions` and `eva settings show`. `eva doctor --fix`, which changes something, is refused.

### Other computers

- Before a message goes to a session on another computer, the card names that session, and the question that the message answers.
- When a project on another computer works only in the sandbox, Eva says so before she asks you and names the agents that can work there. When that computer has no sandbox, she says that too.
- Projects with the same name on another computer are named with their folders, so you and the agent can tell them apart.
- This version and Eva 0.25.0 on another computer understand each other. Until both are updated, 0.25.0 shows only the beginning of a step with more than 10,000 characters, and you allow such a step in its own session.
- When the connection to another computer breaks and then works again, the window of its session goes on by itself after your next answer or message. A computer that does not answer no longer makes the page say that your own Eva has a problem.
- The window for a new session on another computer suggests another project when no agent there can work in the chosen one.
- **New session** on another computer offers every model of Eva Native that is switched on there, your own servers too. The name says which server a model runs on, and the one you choose is the one that starts.
- A question of an agent on another computer shows its choices as buttons, with a box for your own words. Several questions at once show the choices of each.
- A session you started on another computer stands on its card when you open the page again a moment later.

### The terminal

- **`eva` in a folder is Eva at work there.** Type `eva`, write, done: no service has to run, and you can write at once, whatever else is slow. `eva "repair the sum"` sends a message right away, `eva -c` goes on with the last chat of the folder, `eva -r` chooses an earlier one, `eva -m NAME` takes another model.
- What `eva` showed before is now `eva home`, and `/home` in a conversation opens it. `/about` shows Eva's version, the model and the folder. `eva chat` is the same as `eva`; for the agents and chats of the running Eva use `eva chat --agent NAME`, where `eva` is the main agent.
- `eva --yolo` is full access: no question at all, after one yes on a computer. `/mode full` does it in an open conversation and can make it the start of a folder or of all. `/ask` ends it. Wiping the disk or the home folder, and Eva's own settings, stay closed.
- `eva batteries` shows what Eva can use here: browser, web search, documents, voice and more. `eva batteries install all` gets what needs no sign-in, tries each once, and `eva batteries remove` takes it away again.
- `/goal` in a folder lets Eva work on until the goal is reached. `/yolo` is short for `/mode full`.
- `/plan` lets Eva plan first and changes nothing before your yes. `/add-dir` and `--add-dir` open another folder, `--system-prompt` and `--append-system-prompt` take your own instructions.
- Programs of your own run before and after each step, when an answer is complete, and for the last line of the terminal. `/hooks` shows them.
- Ctrl+X, or `/model`, opens one list of all models: those that Eva is set up with, those that answer on this computer, your ChatGPT plan, and services with a key. Type to find one, Left and Right change how long it thinks. Each folder keeps its last model.
- When the chosen model does not answer, your message comes back and nothing was sent. In a folder conversation Eva never takes another model by herself any more.
- At the levels Balanced and Turbo a conversation in a project folder starts in **Smart**, as in Work. In your home folder Eva asks before each change, and at the level Safe before every step.
- A mistyped command is not sent as a message. Eva names the one that is near.
- Eva has a new look in the terminal: a calm start, a work line that says what she does, colours for dark and light windows, and themes of your own. Nothing is written while nothing happens, so a slow connection stays quiet.
- The last line shows how full the conversation is, how fast the answer comes, what it cost, and the tokens, in every chat, in an attached Work session and in `eva run`.
- The plan and the helpers stand above the line you type in, and one row at the end of a turn says how long it took, how many steps, and which files changed.
- `terminal.motion off`, or `EVA_MOTION=off`, keeps everything still. `terminal.screen_reader on` prints each state once.
- Steps are easier to follow, in every chat, in Work and in `eva run`. Steps that only look are one row together, a change stands with its lines, and a failed step says what it ended with. The same step twice stands there twice.
- Ctrl+O shows every step whole: all lines of a change, and all that a command printed. Ctrl+T shows the plan as a list, as one row or not at all.
- A question about a step shows all of its lines first. You answer with the arrows, a number or a letter, and you can say what Eva should do instead. In a chat with the running Eva it says until when it waits. When a very large file is replaced, the question shows every new line and the number of lines that go.
- In the overview (`eva home`) you can write at once: every letter is text. Chats and Work are one list, what is at work has a part of its own, and commands begin with `/`. The keys `n`, `m`, `w` and `q` are gone.
- An answer of Eva Native in Work appears while it is written, on the page and in the terminal. When a model starts its answer again, the rows before it say so.
- `eva setup` lets you choose the safety level with the arrows, and `eva doctor`, `eva route` and `eva work list` break long rows between words. In a script and with `--yes` they work as before.
- A question in the terminal shows every sign of a command. A control sign could hide the rest of the command before; now it is written out, for example as `\x1b`, and an invisible letter as `<U+200B>`.
- What a model or a tool says can no longer change the title of the window, the clipboard or the colours in `eva run`.
- No words are lost any more when the edge of a tmux window is pulled while an answer comes. Ctrl+L draws the rows at the bottom again.
- A long line in a code block appears while it is written, and no longer makes Eva slow.
- Answers in Japanese and Chinese appear while they are written, and their rows break where a person would break them. A single `*` or `[` no longer holds the text behind it back.
- A table appears after its third row, and then row by row. Tables without outer bars, their alignment and `<br>` in a cell are understood.
- Addresses, paths and long names are never cut by Eva, also not in a heading, a table or in code, so that you can copy them. A star in an address belongs to it.
- `~~old~~` stands dim, `&amp;` and the like become their sign, and a progress row that is written over shows only its last state.
- Lines that arrive all at once answer no question, also in a terminal that does not mark a pasted text. They stay for afterwards.
- No words are lost behind dots, quotes and joined emoji that a terminal draws wider than others.
- The row of a command says how it ended in every window, and stands without the `sh -c` that only carries it. Its time begins with your yes.
- When a question runs out of time, the answer is no longer printed a second time.
- In tmux and screen the dot moves twice a second, so little is sent on. In a terminal that says `TERM=dumb` nothing but text is written.
- When Eva is ended from outside or breaks, the terminal works as before. The next start repairs one that another program left broken.
- A key or password that a command prints no longer reaches the model, the window or the saved chat in `eva run` and `eva chat --local`. Until now only the running Eva hid them.
- **The chats of a terminal are on the page too.** While Eva runs, Work lists what you talk about in `eva`, and what is said in the terminal appears by itself. Close it there and, in a project, go on on the page; go back with `eva -c`, and the terminal knows what was said on the page. Nothing in the terminal waits for this.
- Two programs can no longer write into one chat. The second one says that it is open elsewhere, and a chat that a terminal has open cannot be deleted on the page.
- Chats of `eva run` and `eva chat --local` are kept with the conversations of Eva Native in Work. `--continue` goes on with the newest chat of the folder, wherever it began. Older chats stay where they are and go on there.
- `/` shows every command that works in the place where you are: in a folder, a chat with an agent, a Work session, or the overview. Other words find them too, so `/clear` finds `/new`. `?` on the empty line shows all keys.
- `/undo` takes back what Eva changed in files with her last message, and `/redo` brings it again. Eva shows the files first and leaves alone what somebody else changed since. What a command changed stays.
- `/rewind` goes back to an earlier message, `/fork` goes on in a copy, and `/retry` asks once more.
- `/compact` makes the conversation shorter now, `/context` shows what fills it, and `/btw` asks something beside the work, also while Eva works.
- `/mode` and Shift+Tab change what Eva asks you, and `/level` changes the safety level. Only a person can choose more freedom there, never a program that Eva started.
- `/diff`, `/export`, `/usage 30`, `/tasks`, `/memory`, `/skills`, `/goal`, `/review`, `/init`, `/theme`, `/settings` and `/doctor` work in the terminal.
- A line that starts with `!` runs in your shell, and Eva gets the output with your next message. With `!!` she does not.
- Markdown files become commands of your own: in the `commands` folder of Eva's data, or in `.eva/commands` and `.claude/commands` of a project. Eva shows one of a project before she sends it the first time.
- The line you type in has Ctrl+R to find an earlier message, Ctrl+G for your own editor, Ctrl+S to put a draft aside, and brings back what was cut. A long pasted text stands there as a few words.
- `/new` in Work starts a session with the same project, agent, model and mode.
- The agent of the terminal can be built alone, without the daemon, the web pages, the app and the factory. `cargo run -p xtask -- agent-repo OWNER/NAME FOLDER` makes a repository of its own for it. That `eva` also has `eva forget`, which deletes all its chats, settings and keys.

### Files in the terminal

- Paste a copied picture or file into `eva chat` and `eva work attach` with Ctrl+V, drop files on the window, or name them with `/file`. They wait above the line, for example as `[Picture 1 door.png]`, and Backspace takes the last one away. The limits are those of the web page, and of several files those go that can.
- Pictures that are too large, and photos such as HEIC, go as a smaller copy when `sips` (part of macOS), `magick` or `ffmpeg` is there. A copied table is pasted as text.
- Send files with `eva run --file PATH`, up to eight, or pipe a picture, a PDF or a video into `eva run`. When a file cannot go along, the run sends nothing and ends with exit code 2.
- Type `@` in the terminal to find files and folders of the project, and chats, Work sessions, projects and agents when Eva runs.
- Copy the last answer with `/copy`, or its last code block with `/copy code`, over SSH too when your terminal allows it.

### Models with your own key

- Claude and GPT models with an API key now use Anthropic's Messages API and OpenAI's Responses API in Chat, Work and the terminal: tools together with thinking levels, the model's own thinking kept between steps, pictures and PDFs as they are, and cached tokens counted. A picture that a tool opened reaches the model too.
- The thinking levels of these models come from the service's list. `eva lanes add` knows both services by name: `--service anthropic` and `--service openai`.
- Eva says in plain words when a key is wrong, the credit is used up or a spend limit is reached.
- The docs have one table that shows how Eva uses your Claude and ChatGPT, with a plan or with a key.

### Eva Native

- Eva Native opens pictures, PDFs, notebooks, and Word, Excel, PowerPoint and OpenDocument files, and sees pictures from videos when `ffmpeg` is installed.
- A chat goes on without its older pictures when you change to a model that takes none, and Eva says plainly when a model cannot see a new one or could not open it.
- Many agents at once need much less memory: 32 Work sessions that wait for the model, each with about 100,000 tokens, took 91 MB instead of 281 MB together on a Mac. `eva-evals memory` measures this for Eva and for other agent programs.
- Eva Native uses all places of a model server that works on several requests at once (llama.cpp, LM Studio, vLLM), also one that needs a key, and helpers work side by side there. Other requests wait in order without a time limit, and Chat and Work say so.
- While a model lets you wait, Chat, Work and the terminal say so after half a minute and then every minute, and whether it thinks or writes already. The models of a ChatGPT plan do not have this yet.
- Eva Native reads several places of a file in one step, and does not send a text again that the model still has.
- Gemini models with one price for every length get their whole window, 1,048,576 tokens with Gemini 4 Neon. Before, Eva used at most 200,000 on her own.
- When a command prints more than fits, the model can read the rest. Eva keeps up to 1 MB of each output beside the session, without the secrets that she recognises.
- Eva Native can go on with the first report of a helper while the others work, and can stop a helper that is no longer needed or start another in its place. A helper that still loads a slow page no longer holds up the answer or Stop.

### The browser of your agents

- On a Mac, agents work in a small browser of their own, so your Chrome opens windows and links as usual while they work. Eva asks once and gets it from Google (about 100 MB), in the page, in Chat or with `eva doctor small-browser --fix`. Until then agents open no pages, and Eva says why.
- On a Mac the plugins Playwright and Chrome DevTools always use Eva's small browser, also accounts you added earlier. OMP gets it too when it works for Eva, and in a session of Work while it has no browser of its own. In a sandboxed project OMP uses the browser it brings.
- A browser that Eva starts ends together with Eva, also when Eva is killed. A browser that no agent used for 15 minutes ends and comes back with its pages.
- The window in which you sign in for an agent closes when you press **I've signed in**, when Eva ends, and after an hour at the latest. Its first page says so. If Eva and the small program that watches the window are both killed, it closes at once on Windows and usually at once on Linux, and otherwise at the next start of Eva.
- On a Mac, Eva offers Google Chrome for Testing for that window (about 200 MB from Google) before she opens it. For macOS it is an app of its own, so a link you click elsewhere never opens there. You can go on without it, and an agent cannot start the download. If it is in your Applications folder already, Eva uses that.
- On Linux, the sign-in window also keeps a sign-in from its last half minute. Eva asked its browser to end in a way that could lose it.
- On Linux, the desktop of an agent ends together with Eva's helper, also when that helper is killed.
- When you close the sign-in window yourself on a Mac, Eva also ends its browser, which would go on without a window.
- On a Mac, **Health checks** and `eva doctor` name the program that holds a copy of your Chrome or Edge without a window, which can keep your own from opening. On this computer one press ends that copy. An agent cannot do that with `eva doctor`. Eva never ends a browser with a window or one that uses your own profile.

### Fixed

- In Claude Code, Codex and other programs that use `eva mcp serve`, the tools for runs, notes and spaces work. On macOS and Linux they did not find Eva. When she refuses one, the program hears her reason and no longer that the sign-in token is wrong.
- A session that you follow from another computer is no longer called done in the moment after your message arrived there.
- With **Allow everything**, code that names Eva's own folder from the home folder on, such as `~/.eva/secrets.env`, is refused like the same line of a shell. So is a line that puts the home folder into a variable first.
- On Linux, `eva setup` no longer says that Eva is running when she starts only at your next sign-in. It names the command that starts her now.
- After **Stop** in Chat, the list of chats no longer says **Answering** until you open the page again. Enter while Eva answers says why your message waits, and keeps it.
- A session of OMP is no longer called open in OMP because another OMP program ended while Eva looked.
- `eva voice setup` works again when you start it yourself. In 0.25.0 it always refused.
- The model list of Google arrives in Eva Native.
- One damaged picture no longer ends a chat with Gemini. With every model, Eva leaves out only the picture that could not be opened, names it, and goes on with the others.
- A message that a model refuses because of its picture no longer stays in the chat of `eva run --continue` and `eva chat --local`, where it took the earlier pictures away. In `eva chat --local` it goes back into the message line.
- Large screenshots go to Claude as smaller copies, so more than 20 of them no longer make all pictures disappear. The same holds for tall pictures and for those between 7.5 and 10 MB. When no program can make a copy, Eva says which picture the model does not get.
- When a conversation has more pictures than fit, Eva leaves out several old ones at once and names yours. Before, one went at every step, and the service had to read everything again each time.
- A GIF that moves goes to GPT as its first picture. Before, Eva called it damaged.
- A command of `eva run` and `eva chat --local` can read the file you sent along at the place the message names. Before, Eva refused it as a look into her own folder.
- Eva checks a model with an Anthropic key in Anthropic's own way, so a working one is no longer shown as not reachable, and a failure no longer comes with the wrong next step.
- GPT-4.1 and GPT-4o may write answers as long as they can. Before, `eva run` cut them after 2,048 tokens.
- `eva run` ends with exit code 1 when the safety check of the model service stops the answer.
- When the service closes the connection in the middle of an answer, Eva asks again, as she does for other errors inside an answer. If that does not help, she says so in plain words, and also when a model stays silent for its whole time limit.
- A model that stays silent can no longer hold a turn for ever, also when its server keeps the connection open. Eva asks again, or goes on with your next model as long as there is no word of an answer, and says whether the server was reached.
- A model that breaks off after it only thought leaves the turn to your next model. Before, the turn ended there.
- The name of your Google Cloud project no longer stands in saved sessions of `eva run` and in the errors of Google. Give `--project` again with `--continue`, or set it once with `eva settings set vertex.project`.
- When a command prints nothing until its time is up, the model hears that it may wait for something that never comes, and how to go on. In the sandbox of a Mac, Eva now stops everything that such a command started.
- The line about a command shows the part that matters, and not only its first words.
- With Eva Native, Stop ends the request at the model server at once, also while the server is silent, and also for a helper that you or the agent stops. Before, the server went on with an answer that nobody waited for.
- Tabs in a pasted text reach the model as tabs. Before, they became four spaces, and a Makefile or a table no longer worked as copied.
- Chats that begin with the same message wait for a free place at the model server in order, like all others.
- A helper that waits for a free place at the model server says so.
- In `eva work attach` the answer to a message that waited begins in a line of its own.
- Steps that failed or were stopped have the mark for that while Chat works, in the terminal, on the page and in messages. Before, they had a check mark until the answer was complete.
- A model with a key of Anthropic, Google, OpenAI or another known service is called by the name of the service in the model lists. Before, it was an "OpenAI-compatible server".
- `eva work connections` works again when one of your model accounts is with Anthropic or Google.
- After you create a routine, Chat still opens in your last conversation and not in the empty chat of the routine.
- One request with files that were too large no longer makes Eva use a model with a much smaller window from then on.
- Eva Native no longer hangs on a pipe in the project folder or on a document made to unpack endlessly, and says when a document holds no text.
- A new chat with **No project** starts without one, also when its agent usually works in a project. It stopped with "Could not verify the new chat and folder".
- Eva Native can write a JSON file, or a file with only a number, when the model server turns such a text into JSON on the way. Its spacing is then the usual two spaces.
- You are not asked any more about a file that Eva Native's file tools cannot reach. Your yes could not change anything there; the model now hears at once to use another way.
- When a picture of an agent's browser is asked for while a page is coming in, Eva asks the browser again instead of showing an error or waiting twelve seconds for an answer that never comes.
- The tabs of an agent's browser keep their order when a page opens, also in Google Chrome, which names the newest one first.
- On Windows, a sign-in you did for an agent is kept. Eva closes that window the way its X does, so the browser saves first. Until now it was cut off after six seconds.
- On Windows, the small browser for the plugins Playwright and Chrome DevTools can be installed. Eva took the log that this browser writes for damage.
- On Windows, a question about a step of an app or of your Chrome that names a web address comes at once. Eva took the end of the address for a folder on another computer and looked there first, which took over 20 seconds for each look and went to that address before you had said yes.
- On Windows, no mode lets an agent wipe a drive, a system folder or a home folder, also that of another person, whether it is written as `C:\Users`, as `/c/Users` or `/mnt/c/Users`, as a share of this computer, or with a pattern such as `C:/Us*`. System folders written the Linux way count too, such as `/usr`. The same goes for a line sent to another computer.
- On Windows, Eva knows a program by its name, also as `rm.exe`, `npm.cmd` or with its whole path. `git.exe push --force` is now judged like `git push --force`.
- On Windows, Eva reads lines for `cmd`, PowerShell and WSL. Looking around, tests and builds such as `cmd /c dir` or `Get-ChildItem` no longer ask, and neither does ordinary work in the project: files made, copied, renamed or removed there, its own scripts, conditions, loops and variables whose value stands in the line. Such a line is judged by the same rules as a line for Git Bash. Wiping and Eva's own folder are refused, and a line that she cannot read for certain still asks, unless you allowed everything and unticked both boxes.
- On Windows, a line for `cmd` or PowerShell asks when it runs a `.cmd` or `.ps1` script that the line itself has just written, when it goes by a short name such as `ENV~1`, and when a tool such as `sc`, `reg`, `netsh` or `certutil` does more than look. `robocopy`, `xcopy` and `findstr` are read with `-` in front of their options as with `/`.
- Eva's own folder stays closed to agents when a line names it with a pattern, an unknown variable, the home folder of another person or its short Windows name.
- On Windows, a project is recognised however a step writes its folder, such as `/c/work/demo-repo`, `/mnt/c/work/demo-repo` or in other letter case, so such steps no longer ask as if they were outside.
- A program of a project that is called `format` is no longer refused as if it wiped a drive, and a search for a text such as `/` no longer counts as reading the whole disk.
- On Linux, a server that a command started in the background goes on when the time of that command is up, also when the program in front does not listen to Ctrl-C.
- On Windows, the check of a new skill no longer takes harmless commands for dangerous ones.
- On Windows, the list of work copies names the ones that Eva made as Eva's own.

## [0.25.0] - 2026-12-23

### Eva as an app

- Eva has an app for the Mac: one window with her pages, already signed in, an icon in the menu bar with what waits for you, and a disk image to install it. It holds all of Eva's programs, and an Eva that is already on the Mac is used as she is.
- The Mac app has a menu **Computers** and shows the Eva of another computer in a window of its own. It opens the last one again when that computer answers.
- Eva for Windows comes as one setup file: it installs without an administrator, starts Eva when you sign in, updates a running Eva and removes everything except your data.
- Eva for Linux comes as a .deb and an .rpm package for x86_64 and ARM64, with a menu entry that sets her up on the first start.
- The first window after an installation signs you in with one press, without looking for a token.
- The first day is shorter: setup says each thing once and signs the first browser in, First steps offers a model server that already runs with one press, and the first model becomes the default.
- First steps and Settings show the permissions of this computer with their state now and one button each. Only a page on that computer can ask for them; a phone sees the state.
- Notifications carry Eva's own name and icon on a Mac and on Windows, and pressing one opens the page it is about. On a Mac without the app they still come through Script Editor and say where to look in Eva.
- Eva tells you once when a question or an approval waits, when a goal is over, and when a Work session of more than two minutes ends, but only while you are not looking at her. The notification names the place and never the content. The notifications setting turns it off, and in the Mac app you can pause it for an hour.
- The question before Computer Use is one short sentence, on a Mac from the Eva app. Return, closing it and no answer within 40 seconds all mean no.

### Speak to Eva

- Press the microphone in the message box of Chat or Work, or Cmd+I on a Mac and Ctrl+I elsewhere. Your words appear while you speak and stand in the box as text when you press again. Eva sends nothing by herself, and spoken words cannot answer an approval.
- The sound stays on your own computers and is never written to a file. A model on the Eva you opened writes it down (whisper.cpp), and Eva gets it only after you press **Get it**.
- On a Mac with macOS 26 or newer, the Eva app writes your speech down with Apple's newest engine. The text is there a moment after you stop, and macOS asks only for the microphone.
- When the Mac can write down your language but does not have it yet, for example Swedish or Turkish, the message box offers it with one press. You can cancel the download.
- Choose up to five languages. With several, the text usually stands in the box about a second after you stop. Without a speech model you can change the language in the list, and what you said is written down again.
- You can speak on while the words before are still written down. If something goes wrong, what you said is kept for **Try again**.
- When your own speech server is away, Eva names it before she offers a download, and the next press finds it once it is back. `eva voice` shows, sets up and measures speech in a terminal.

### Ask for it in Chat

- Ask Eva in Chat to test a routine or a team and you get the whole answer, for a team the one of its last member. In a routine's own chat, "it" means that routine.
- Turn a connected app off by asking in Chat. Its key stays, and one press turns it on again.
- Ask Eva for something like "every morning, open my calendar and send me a brief". She prepares one card with the agent, its own browser and the schedule. Nothing is created before you accept it, and you can change the time or ask for a change first.
- Eva can explain a problem with herself in Chat and offer the repair. It runs only after you approve it.
- **My Chrome** lets an Eva Native chat use the Chrome you are signed in to. It starts off, asks before every change, shows each step in words and stops with one click.
- A setup that needs a signed-in website offers your own Chrome first, so you use the sign-ins you already have. Only your click on this computer turns it on, for one routine and the websites you listed. The routine only opens and reads them, in tabs of its own, and waits while Chrome is closed. The agent's own browser stays the other choice.
- Routines can run on chosen days or once, try again after a model failure and compare with their last answer. When a site shows a sign-in page, the routine says where to sign in.
- A setup made from Chat keeps its open steps with the agent and the routine. The card, Overview, Agents and Routines all show what is missing with the button that does it, and every step can be repeated.
- A routine that needs a sign-in or a connected app waits for it, says so in plain words, and starts by itself afterwards.
- **Change in chat** opens the chat that made an agent or routine, so you can change it by talking. You can also ask Eva to test, sign in, pause, resume or delete a routine.

### Chat and Work

- Ask Eva about your other computers in Chat and Work: what runs there, what you did there yesterday, or let an agent there do something and tell you the result. A result that takes longer comes into the same chat later, and the chat tells you when that agent waits for you or was cut off because Eva restarted there.
- Ask Eva what is on the browser, or to open a page and show you, and one button under her answer opens her own browser and goes on with your question. When you want to see what she searches, she works in that browser beside the chat.
- A chat that could not be started leaves no empty chat behind, and your text stays in the message box.
- When a model server on your computer or in your network is busy with another request, Chat and Work say so, and change to Reading and Thinking when it begins. Stop works at once in that time.
- Formulas in answers are drawn instead of shown as raw LaTeX. Prices, shell variables and code stay as they are, and Copy still gives the original text.
- A Persistent session puts a question on the page once, says that the work goes on while a question waits for you, and stops saying so when you have answered.
- A Persistent session goes on with its other tasks while a step waits for your yes, and a step that a rule stopped is no longer told to the agent as your no.
- A Persistent goal rests while an agent on another computer works for it: Eva asks no model meanwhile, says what it waits for, and goes on when that agent is done or needs somebody.
- A command that fails on another computer is a failed step, so a Persistent goal does not count a failed test there as proof.
- A No counts the same wherever Eva Native asked, also for a look on the web or an app, and a refused step is not listed as something that was tried and failed.
- What you press in Chat and Work while the page still loads is kept, and the result of a job in a folder stands once in the chat. "What did we make so far today?" covers the other chats of the project when the agent may look into them.
- Closing the window or loading the page again no longer ends an agent's screen: a running answer goes on there when the page is back within three minutes, and otherwise continues with public pages. If the agent's browser stops, Eva starts it again once and says so.
- After a restart of Eva or a lost connection, the chat finds the running answer again by itself or offers **Go on**. Nothing is sent again without your press.
- **Session history** shows the earlier sessions of every folder on this computer, from OMP, Claude Code, Codex, Pi, opencode and Hermes. Search by words, or pick one program. A session that is still open in its own program is marked **Running** and is not continued, so two programs never write to one session. **Continue** goes on with an earlier OMP, Claude Code or Codex session in Work, and **Start a new chat with its history** brings what was said into a chat with Eva. The earlier sessions of another computer open on its card.
- After **Continue**, **Show earlier** on the Work page brings what was said before in Claude Code, Codex or OMP. A session that Work already has is not started a second time.
- Bring a chat along now opens a chat from Claude Code, Codex, OMP, Pi or OpenCode directly in Eva, and Eva herself can tell you where to find it, how to change a key, move your settings and stop her.
- Several chats can answer at the same time. A failed or stopped answer keeps its finished steps and says one next step.
- A chat opens at its newest message. Forms, filters and launchers keep what you typed or chose when you visit another page, press Escape or reload. Passwords and unsaved permissions are never kept.
- Chat has one list of agents with their own chats, the conversation in the middle and Overview at the right. The side panels hide by themselves when a window gets narrow and come back when there is room. The message box keeps text, attach, model and Send in view.
- Right-click, long-press or use the … button on a chat, message, agent, project or Work session for one menu, with actions such as open beside, use in another chat, copy link or ID, export, quote and branch from here.
- Type @ in the message box, or paste the link or ID of a chat, to mention chats, Work sessions, agents, files and projects. The model gets a short, marked quote, and Eva Native can read more of a mentioned chat when recall is on.
- Work shows a session as a conversation with what is done, what is left, what waits for you and what comes next. Rename, archive and delete sessions, see their Git changes, and create a handover with recognized secrets hidden.
- Stop works the same for every agent: waiting messages stay on hold until you send or remove them. Codex, Claude Code and Eva Native keep the conversation between messages.
- Eva Native goes on by itself in Work while tasks of its list are open, and after the step limit of a turn, instead of waiting for the word "continue". It stops at a question, after Stop, and when a round brings nothing new.
- **Persistent**, a round button beside the thinking level in Work, lets Eva Native work on one goal until it is reached. Every finished task needs a check that ran, you set how long it may take, and the goal goes on after a restart of Eva.
- Suggestions at the end of an answer are up to three buttons in Chat and in Work. Finished steps in a Work session fold into one line per group, and a failed step stays in view.
- The agent in Work knows from the start which common programs, such as `git` or `docker`, this computer has.
- When you end a session, Eva removes its separate worktree only if nothing in it can be lost. **Work copies** lists the rest with the reason and size. Eva can also clean up finished copies: off, after asking you (the default), or by itself after some days. A removed copy can be brought back while Git still has its last commit.
- **Release plans** move projects from one branch to the next in order. You approve one exact revision, and a new revision needs a new approval. Eva never pushes, merges or deploys for a plan.

### Message box, modes and approvals

- Two computers of yours can work together without questions. Say yes once on each: **Works freely** on the card of the other computer, and **Let my other Evas work freely here** on that computer, or `eva machines free-work on` in its terminal. As long as one yes is missing, Eva asks as usual. Paying, publishing and deleting outside the project still ask unless you untick them, and what Eva refuses in every mode stays refused. One press turns it off, and a computer that you remove or that gets another address asks again.
- A command that an agent runs through `script` is now checked like every other command. Before, Eva did not look at what `script` would run.
- Smart no longer asks about a file or folder that a command makes for itself with mktemp, tells Eva Native of mktemp before it asks about a file in /tmp, and now asks when inline code names a file with passwords or keys.
- The agent no longer hears that you refused a step when a question ran out or the turn was stopped, and the last look at a goal sees what the checks printed and which files were written.
- The message box has one calm row in Chat and in Work: a plus button for files, project, apps, skills and templates, then the project, the mode, and the model with its level. Press the model for a slider of its levels, with the menu of models one press away.
- Four modes say when Eva asks: **Ask for everything**, **Ask for changes**, **Smart** and **Allow everything**. The last one belongs to one chat or Work session. It still asks before paying, sending or publishing in your name, and before deleting outside the project, until you untick these two boxes.
- A command for another computer goes by the same rules as one for this computer. Eva reads what stands behind `ssh host`, what `mosh`, `rsync` and a `ProxyCommand` start, and a script that is fed to a shell, so wiping a home folder or changing Eva's own settings there is refused in every mode.
- A risky command for another computer asks once: the card shows the reasons of both computers, and your yes counts at both, for exactly that command. Both Evas need this version.
- A step that waits on another computer is shown with its reason and its folder. A command that could not be shown whole cannot be allowed from here. Of a file or a change with more than 4,000 characters you see only the start, marked "… (excerpt)", and can still allow it.
- Agents on another computer work without questions only as long as both computers allow it. When you take your yes back, Eva tells the other computer at once, and the card says if it did not hear it.
- Every folder inside a sandboxed or hidden project keeps the rules of that project, also when a session continues from Session history or is started by another Eva.
- The card for starting an agent on another computer names the program, the model and the project or folder that are really used. The audit log has the name of a computer instead of its SSH address.
- In every mode Eva refuses commands that wipe a disk or a home folder, and changes to her own safety level, approvals or keys.
- **Allow once** and **Allow this kind for the session** answer one request or all like it. A request shows the command as you would type it, its folder, the lines a file change touches or the address of a page, and why Eva asks. Enter or A allows once, S allows this kind and D denies.
- Name the level in your message, such as "with gemini 4 neon xhigh" or "use low effort": Eva Native sets it before the answer starts, says so in one line with Undo, and offers a switch when you name another connected model. The level a model really uses always stands beside its name.

### Files, videos and folders

- Drag files onto Chat or a Work session of Eva Native, paste them, or choose them behind the plus button. Pictures, PDFs, videos and texts wait above your message, and a file that cannot go along says why.
- Work sessions of Eva Native take every kind of file. The agent reads it, watches a video, and copies a file into the project when you ask. The Files list renews itself, and a file named in an answer opens there with one press.
- Eva reads PDFs in Chat and Work: models on Google Vertex AI get the file itself, other models get its text.
- Eva can watch videos: attach an MP4, MOV or WebM file up to 500 MB, or name one in a Work project, and Eva Native answers with times, looks closer at a moment, or writes a transcript. If the model takes no video, Eva asks once whether a connected model may watch, or works from pictures made on this computer, and always says who watched.
- Ask Eva in Chat to work in a folder, or to create one. One card shows the folder, task, model, level and access, and one press starts a Work session there. Its result comes back to the chat.
- Eva Native can hand parts of a Work session to up to four helpers that read files, search the web and use connected apps side by side, under the questions of that session.
- Research in Work shows its sources: a folded list under the answer names the pages Eva found and opened, and marks links that Eva never opened.

### Teams and routines

- Every run of a routine that watches a folder is private, also when you start it by hand or when the file is a PDF. `eva routines add --model` chooses the one model that answers.
- Routines can run on days of a month, such as the first Monday, the 1st and the 15th or the last day, every few weeks, and several times in one day. Chat, the Routines page and the terminal show the next three times before you save.
- When no schedule can keep a wish, such as every 90 minutes or every Monday except holidays, Eva says so and sets up nothing else instead.
- A routine can also send its whole answer to your Telegram chat. You turn this on for each routine at the computer that runs Eva, and every run says whether its answer was sent.
- A routine can watch a project by its name, and of a changed text file it is told only the new and changed lines.
- Ask for a small team in one sentence: one card shows up to five agents with their jobs, times, models and who hands results to whom, and one press sets up all of them or none.
- A routine can start after another routine and work on its result, or when a public web page or a project folder changes. When there is nothing new, it does not start.
- A routine that finds something worth following can propose a new agent or a folder task. Nothing is created until you press the button.

### Plugins and connections

- Chat tells you when Brave Search or Tavily refuses your key while you connect it, and a pasted key that reads like words is hidden too.
- Connect any app or tool server from one box in **Plugins** and **Connections**, or with `eva mcp add`: paste a link, a command or JSON, or type a name. Eva shows what it understood, asks only for what is missing, checks the server, lists its tools and lets you choose who may use it. Asking for an app in a chat shows the same card.
- Eva finds tool servers you already set up in Claude Code, Codex, Cursor, VS Code, OMP, Hermes, goose and other programs, without copying their keys. Hosted servers that offer it let you sign in with the browser, and Eva renews that sign-in.
- Linear, Notion, Jira and Confluence, Stripe, Cloudflare, Hugging Face and Vapi connect with a browser sign-in, without a key and without installing anything. **Use a key instead** keeps the former way.
- Every connected app has one page: on or off, who may use it, and the three rows **Reads**, **Changes** and **Deletes, sends or pays**, each with Allow, Ask or Off. A row opens to its single tools. The same choices count in Chat, Work, routines, `eva run`, other programs and the terminal (`eva plugins`).
- A newly connected app is on for Eva's agents at once. It reads without asking and asks before changes. A server you pasted asks before each step until you let its reading tools run.
- The question before a step of an app is the same in Chat and Work. It names the app and the values that matter, and offers no lasting yes for deleting, sending or paying. New or changed tools ask until you have seen them, and **Off** holds in every mode.
- Opening **Plugins** starts no program and makes no network call. It shows the last known tools with their age.
- Programs that use Eva's tools through `eva mcp serve` or `POST /api/local/mcp` can call the tools on **Allow** and no others. My Chrome is never offered to them.
- A key you type in a message is hidden from the model and the saved conversation, also in Work and in messages from your phone or a bot, and the connect card can use it with one press.
- When an app refuses its key or does not start, Eva says why in one plain line without showing the key, and offers **Change the key**. A Work session lists the apps its agent can use and lets you allow or add one there.
- On a Mac, an app or a model server that refuses a request and hangs up at once no longer ends the step with a false network error now and then.
- After a sign-in in the browser you see a page of Eva that says whether it worked. **Start again** makes a fresh link when the old one has run out.
- Computer Use shows how far its installation is, goes on when you close the window, and can be cancelled without leftovers. On a Mac you pick the app from a list, and Eva names a missing permission with a button to the right settings page.

### Models and accounts

- The Models page says in one place which model answers new chats and which one takes over. **Make default**, the order and leaving a model out are all in that list, by button, keyboard or dragging.
- A model of an account can now take over in Chat, or be covered by another one, but only after you allow it. The first time another provider could answer for an account, Eva asks you once, right where you pressed. A line under the answer says when another model took over and why, with a button to repair the account. Without takeover your chats stay with the default model, also while it is not ready.
- An open chat whose model does not answer offers **Answer with** your default model. One press sends the question there.
- Your default model also answers programs such as Codex CLI. You can make a model the default from the model menu in the message box, too, and `eva lanes` shows the same order in the terminal.
- When a model account stops working, the Models page says when and why in plain words and puts the repair in front. You can change its key under **Manage** without losing its models or chats. A model has the same name there, in chats, on cards, in menus and in the terminal.
- Ask Eva in Chat to change the default model or what takes over, for example "make Gemini my default". She shows a card first.
- Eva Native can use the models of your ChatGPT plan through the Codex program on Eva's computer, in Chat, Work, routines, agents, `eva run --account chatgpt`, `eva chat --local --account chatgpt` and the model order. Only Eva's tools and approvals are part of the conversation, and Eva never reads the sign-in.
- When no API account, model server or lane is set up, Eva Native uses a ChatGPT sign-in it finds in Codex without being told.
- Eva takes a model's context length, longest answer and thinking levels from the service's own list and says when a value is a guess. A level that a model does not know becomes the nearest one it has, and a level that a service refuses is left out instead of ending the turn.
- **Models** starts with what you use now and what was found on this computer: sign-ins, keys in the environment and running model servers.
- Chat, Work, agents, routines and the defaults share one model menu. Search the models of all your accounts, filter by provider, mark favourites and choose the effort beside a model. **Edit models** decides what the menu shows, and **Add custom model** takes any model ID. Choose a model and Eva picks the program that can use its account.
- **Models** is one page with your defaults and one row for each account. `eva models menu`, `on`, `off`, `add`, `refresh` and `use` do the same in the terminal.
- A routine and an agent can have a model and effort of their own, and a running Work session with Eva Native, Codex or Claude Code can change them.
- Each service gets only an effort level it takes, and Eva says when another level was used. Codex, Claude Code and Antigravity take a model and effort through their own options.
- Eva calls an agent signed in only after the agent's own status command says so. A key found in the environment is used by name and never copied.
- When a model stays silent for its whole time limit, the next one in your order answers. When none answers, the message names one next step.
- A setup file moves connections and choices to another computer without keys and says what it left out.

### Eva Native and `eva run`

- Chat and Work of Eva Native fit a small model window: with 8,192 tokens about two thirds are free for the conversation at the first message, where Chat could not start before. Tools and explanations that a request does not need wait until they are needed; larger windows are unchanged.
- After Eva shortens a long chat in a small window, the model is told to read a file or page again before it says that it does not know something.
- The last check of a goal knows what you answered during the work, so it no longer refuses a finished goal because it saw no proof of your answer.
- Eva Native gets along much better with a small context window: a long conversation is shortened once with room to spare, so a local model no longer reads everything again at every step.
- When a model writes the same passage again and again, Eva stops the reply and asks once more, instead of keeping you waiting for minutes. If a model server closes the connection without a word, Eva asks again instead of showing an empty answer.
- Eva asks you only what she can neither find out nor sensibly choose herself, and her questions appear quickly with local models.
- Persistent sessions write their results into the files as they go, keep one task list after a restart, and tell you when the model server is back.
- The page of a Work session says when the model is thinking, and **Stop turn** ends it at once.
- Work with Eva Native goes on after a restart: Resume continues the request that was cut, a Persistent goal keeps its changed files and unanswered steps, and its report keeps what earlier task lists finished.
- You can steer Eva Native from the page while it works, and name another connected model without its version to get the button that switches to it.
- Eva Native now gives a model the room it really has: your setting, what a model server on this computer has loaded, a limit learned for that model, or a known Gemini size. Before, `eva run` assumed a small window, forgot what it had read and read it again. `--window <TOKENS>` sets it by hand.
- `eva run` is made for scripts. Only the answer goes to standard output, `--json` gives one result with the answer, tokens, steps and session, and the exit code says how it ended. Pipe text in, for example `git diff | eva run "Review this change"`. The old one-event-per-line output of `--json` is now `--output-format stream-json`.
- Tool steps work with OpenAI, OpenRouter, xAI, DeepSeek, Mistral, Groq, Together, llama.cpp, LM Studio, Ollama, vLLM and Vertex in the form each one uses. A field that a server refuses is left out, and a server that is briefly unwell is asked again.
- Your newest message is always sent whole, even when a long task makes Eva summarize earlier steps. A shortened tool result says what is missing and how to read it again.
- Long command output keeps its start and its end, so the error at the end of a log is not lost. A command that leaves a program running in the background no longer blocks the answer.
- A command may run for 2 minutes unless the agent asks for more, up to your limit: `--command-timeout` in the terminal, `command_limit_secs` under `[harness]` in `eva.toml`. The question before a command names its folder and its time.
- Long tasks can finish. The step limit is now 500 for `eva run` and `eva chat --local`, 200 for Chat and Work with Eva Native (`max_steps` under `[harness]` in `eva.toml`) and 100 for routines.
- `eva run --check "COMMAND"` lets your own command decide when the work is done. When it fails, the model reads why and goes on, up to `--check-rounds` times. Exit code 6 says that it still fails.
- Models that learned another agent program are understood when they use its names for the arguments of file, search and command tools. You approve the call exactly as it will run. When an argument is missing, one answer lists all that the tool takes.
- When the text of an edit is in a file more than once, the model is shown the places so that it can pick the right one. When a file changed after you saw the change to it, Eva asks again.
- A server that a command starts with `&` goes on when the command runs out of time. A line that a program prints again and again is shown once with its count.
- Eva counts what she really sends and goes on from the size the server reported, so a long conversation is shortened in time and the whole answer still fits.
- A local model that cannot use tools is named before the first task. A sign-in that runs out during a task on Vertex is renewed once, and a refusal because of an empty balance is explained.
- Eva Native can use plugins with very many tools, reads text files that a plugin returns and sees the end of a long plugin result.
- `eva run`, `eva chat --local` and Work sessions with Eva Native start from a short prompt and six tools for files and commands. The other tools wait until the model asks for them. The model learns the folder, the date, the Git state and the project's `AGENTS.md` or `CLAUDE.md`, and the rules file of a folder when a step first touches that folder.
- The model writes one line for the shell instead of a program with a list of arguments. In **Smart** and **Ask for changes**, a line such as `cargo test 2>&1 | tail -5` runs without a question when every part of it is a recognised test, build, linter or read.
- A reply that breaks off is asked for again, so one hiccup of a model server no longer ends a long task. Eva sends a model its own thinking back while a turn runs, corrects harmless mistakes in the arguments of a call, and shows the closest lines when an edit does not match.
- Eva asks a model on your own server for a medium effort level when you chose none, or for the nearest level that server takes. Before, some models then thought at their highest level, which could take minutes.
- You can choose the level for such a model in Chat, Work, agents, accounts and lanes, with `--thinking` for `eva run` and `eva chat --local`, with `eva work start --effort`, and with the setting `local.thinking_level`. Eva offers only the levels the server says it takes, and **Model's own** leaves the level to the model. When your server refuses a level, Eva goes on without it.
- When a file, folder or program is not found, the tools name the likely one. Search leaves out build output and says so, reads UTF-16 files and is not caught by links that lead in a circle.
- Eva Native on Google Vertex AI waits up to 45 seconds for Google's sign-in tool, asks it once more when it is too slow, and says after a few seconds what it is waiting for. A missing sign-in is still reported at once.
- `eva run` and `eva chat --local` can reach Gemini on Vertex AI through a relay of your own, without `gcloud`: set `EVA_VERTEX_BASE_URL` (or `--server`) and `EVA_VERTEX_RELAY_KEY`. Plain `http://` works only on this computer and, with that key, in your own network.
- `eva run` ends in an orderly way on SIGTERM (macOS and Linux): it stops the running step, prints its result and ends with exit code 130. With `--output-format stream-json` it prints a `usage` line with the tokens so far after every reply of the model.

### Measuring

- `eva-evals compare` shows the tokens and seconds of every changed task and says in plain words whether a difference is larger than chance. It can also compare two agents from a saved `eva-evals agents` report.
- `eva-evals` shows tokens per solved task and, with `--repeat`, the likely range of the share that passed. A number that an agent does not tell is shown as unknown instead of 0.
- `--level long` is for tasks of up to 30 minutes and 400 steps. The measuring guide has ready programs to compare Eva with Goose, OMP, Pi and FreeHand on the same model.

### OMP

- OMP in Work keeps all its own tools next to the plugin tools you choose, in a separate worktree too, and gets them back on resume. **Only these tools** stays as the limited choice.
- Work shows how full OMP's history is, lets you shorten it, lists its helpers with Open, Message and Stop, takes images and shows plans with Approve and Refine. Type `/` for OMP's commands. Copy a session or export it as a web page.
- Give an OMP session skills that Eva allows. Eva asks before OMP starts a helper, and before OMP's own settings would skip a question.
- A session whose model is gone continues with another one that you pick.

### Agents, screens and other computers

- Open the whole Eva of another computer with one press, from the menu at the top left, from its card in **Computers** or with `eva machines open NAME`: her chats, agents, models and Work, signed in, over the SSH connection you already have. When the connection breaks or this computer was asleep, the page says so and goes on by itself. An Eva that is stopped there can be started from here.
- The sign-in of the other Eva stays in the memory of the opened page. No agent, routine or phone can open another computer’s Eva.
- **Computers**, **Agents** and `eva machines agents` show first who works on another computer: the sessions of the Eva there and the agents she did not start, each with its program, folder, tmux session, title and when it last wrote. When a computer does not answer, its last answer stays with its age.
- Choose an agent on another computer to see the text its tmux pane shows now. Lines that seem to hold a password or key are hidden, and nothing can be typed there.
- Start, follow, answer and stop an agent on another computer from the page **Computers**, also on your phone. For each agent you choose whether it may use your other computers: **Off**, **Look only** or **Look and work**. Eva herself starts with **Look and work**, every other agent with **Off**. Eva asks before she starts anything there, and a risky command comes back to you with its reason.
- On a Mac, agents work in a small browser of their own, so your Chrome opens windows as usual while they work. Eva asks once and gets it from Google (about 100 MB).
- An agent with its own list of tools gets only those, in Chat, Work and routines alike. A new switch, **May use the internet**, turns off web search and page reading for one agent, and new agents that may only read start with it off.
- When you chose a model for an agent, no other model answers in its place, also in a chat from Telegram.
- The Screen panel and the chat show the same button, and **Give control** is one press. After you were away from the page, a complete answer has no button any more.
- Agents use web pages by numbered items, look again when a page changed and stop at private fields. Watch the screen live next to its approvals. Only plain clicks can be allowed for a whole site.
- Agents can search the web without a key or an account. Eva asks your own search service first, then DuckDuckGo, Parallel, Keenable and Exa, and moves on in the same call when one does not answer. **Settings > Web search** chooses the first source, takes a SearXNG address or turns search off.
- The sign-in window opens the pages where you sign in, and each site can be opened again at any time. After **I've signed in** Eva checks every site and shows whether it still asks for a sign-in.
- Eva recognises checks for robots, never answers them, and asks you to take over when the page itself is needed. A routine names the site as unread and goes on.
- At the Balanced and Turbo levels an agent opens public web pages and goes back in its own browser without asking. Clicking, typing, sending, downloads and private addresses still ask, and at the Safe level everything does.
- See and manage the Eva on another saved computer over SSH: its agents, routines, live sessions and what needs you. Copy an agent there or back after reviewing every text. Routines arrive switched off, and chats, notes, keys and sign-ins are never sent. New commands: `eva overview`, `eva machines agents` and `eva machines copy-agent`.
- The companion shows what Eva is really doing, can be moved, keeps away from buttons and text, and no longer gets stuck after an interrupted drag.
- Add another computer on the page **Computers** with its address, your user name and its password. Eva uses the password once to add a key of its own there and never stores it. Where no password is taken, it gives you one line to paste.
- Before the first sign-in Eva shows the key of the other computer for you to compare, and it stops when a known computer suddenly shows another key. Each saved computer is one card that says plainly why it cannot be used.
- Eva can replace a screen helper that it did not install itself, and keeps the old file beside the new one.

### Memory and skills

- Eva Native writes and improves skills of its own while it works and after a correction or a hard task. Each change is one line with **See** and **Undo**. **Skills → Eva learns by herself** can ask you first or be switched off.
- Ask Eva Native for a skill in Chat or Work, and it shows up to three from the public hubs with what each one holds, its licence and the result of Eva's check. The Skills page offers the same search.
- Eva Native uses skill folders that are links, so skills you share between agent programs reach her too.
- Eva takes no skill that hides a program in a `node_modules` folder or tells an agent to run one as soon as it is added, as thousands of fake skills in public lists did in December 2026. It skips such a skill folder on your computer too, and asks before a command such as `npx skills add`.
- Eva ranks notes and earlier answers by fit, age and use with a small Rust module on your computer, `eva-recall`. Edit, replace and undo notes, and choose between two similar rules.
- After a correction, a stated wish or a hard task, Eva looks back with the model that answered. What she learns goes into a skill of her own. A note, or a better version of a skill of yours, waits as a draft: you see the changed lines first and can undo them.

### Terminal

- `eva history --all` lists the earlier sessions of every folder, with `--words` to search and `--before` for the next page. An ID is enough to show, resume or carry a session, whatever folder it ran in.
- `eva machines agents NAME --screen SESSION` prints what the terminal of an agent on another computer shows, with passwords and keys hidden.
- `eva plugins who` shows or chooses which agents may use an app.
- `eva` by itself opens a home screen with what needs you, agents, chats, Work and projects. `eva chat` uses the same agents, chats and approvals as the web interface when Eva is running.
- An approval in the terminal takes only a key pressed after it appeared. `eva work` lists, opens, names, archives and answers Work sessions. The older name `eva session` still works.

### Health

- `eva doctor --fix` and **Settings → Health checks** repair a broken settings file, open file permissions or an old model server record, keep a copy and show the change first. Eva starts with the last working settings when the file is broken.

### Updating and going back

- Eva opens the data of 0.24.1 as it is. Copy the data folder before you update: that copy is the safe way back.
- If you go back to Eva 0.24.1, it shows your agents and opens conversations written from this version on. Later choices of an agent, such as no internet, are kept for when you return. An app that you turned off or limited to some agents is closed there instead of open to every agent. The [maintenance guide](docs/maintenance.md#going-back-with-newer-data) says what else an older version does with newer data.

### Pages

- Settings, Connections and an empty Work page use fewer and plainer words. `eva try` signs in your browser with a link that works once.
- Every page has the same heading, spacing and words. The menu follows the order in which people need the pages.

### Fixed

- A yes counts in the first and in the last moment of a question. Before, a very fast answer could close the card while the agent went on waiting, and a very late one could say approved while the step did not run.
- The message box names the model that really answers when a model of an account is the default for new chats.
- A message sent right after Chat opens goes at the first press. Before, Eva could answer that the conversation had changed. Enter while Chat is still loading is kept and goes as soon as the page is ready, or the page says what is missing.
- When the model, access or rights of an agent were changed elsewhere, Chat says so, and a refused message is never lost, even if you typed on in the meantime.
- The cursor stays in its field in Build and Settings while the page reads more in the background.
- A routine that watches a folder also starts when a file is deleted there.
- A local request could end with "Invalid argument" in place of its answer on a busy Mac.
- On a busy computer the answer of another agent's program that had just ended could be lost, and Chat said that it finished without returning text. Eva now waits a moment for its last lines.
- An Eva started from the terminal menu keeps running when the terminal closes and can be stopped with `eva service stop`, and a new folder made for a task is no longer made a second time inside itself.
- Reading a web page with a broken tag could hang a session.
- The archive in the chat list stays open when the list is drawn again right after you open it.
- Finished steps are no longer lost with "database is locked" when two parts of Eva write at the same time.
- Opening **Plugins** no longer makes macOS ask for your Keychain after Eva was updated. Eva only looks whether a key is saved. macOS can still ask when an app is used.
- When a saved plugin key is unavailable, Eva suggests unlocking the host's credential vault before replacing the key.
- The computer check recognizes valid Chat engines, `chat_mode`, `[freehand]` and `[terminal]`. It still flags misspelled settings.
- The Windows tray finds Eva at her last working address when any setting in `eva.toml` has a wrong value.
- When your message has an attached file, Eva Native drafts a note for review instead of saving it directly.
- **Notes for every chat** stays open and shows its result when Settings is drawn again.
- A command with an argument that Eva does not know no longer runs on its own in Work; Eva asks first.
- A model that writes a long file slowly is no longer cut off after four minutes.
- On macOS and Linux, the commands of Eva Native, Codex and Claude Code end when Eva stops.
- An answer from Vertex that breaks off is no longer shown as complete.
- Chat keeps an edit, its files and a refused question in their own chat when you open another one.
- The terminal chat keeps the model, apps and text you chose when a message is refused, and `eva resume` finds older chats and Work sessions by ID.
- Today no longer says that nothing needs you while another computer does.
- An agent's browser no longer reports a step that did not happen and cannot open Eva's own port under any name.

## [0.24.1] - 2026-12-21

### Fixed

- A screen viewer now reuses the picture it already has while the pixels stay the same. This avoids repeated image transfers over SSH. A new viewer or a missed frame still receives a full picture.
- Linux desktops now report PNG correctly. Private browser frames use JPEG.

## [0.24.0] - 2026-12-21

### Agents and projects

- Build a specialist from nine editable templates or start blank. Give it instructions, a project, skills, a model, a working context limit and a browser. Pin agents in Chat and choose an optional pixel companion.
- Open Overview next to a conversation. Resize the panel, inspect a local project file, review recorded tool actions or open a separate terminal. First steps and Settings now include device permission checks for Windows, Linux and macOS.
- Type `/team` in Chat or open **Plan Work**. Review up to four independent jobs with different projects, roles and models. A launch ticket protects against accidentally starting the same job twice after losing a response.
- Connect another assistant with `eva mcp planner` and the `eva-team` skill. The planner prepares a portable draft without access to files, accounts or session launch.
- In Eva Native Work, **Project tools** keeps conversation history and lets a compatible model read, edit and test a project. Existing message-only sessions keep their access. Smart is the default where the computer allows it. Full access requires Turbo and an explicit choice.

### Screens and remote sessions

- Start a separate browser per agent on Windows, Linux and macOS. A Mac browser clears site data on close. Linux also supports a virtual desktop. You can take control back during a turn.
- Check and install an optional helper on a saved Linux or Mac SSH computer. It runs on demand. A separate screen shares the privileges of the operating system account.
- Type `/remote` to check a remote project folder and review a proposed task. Launch OMP in a dedicated tmux pane with a specific preset. Preview the pane before sending input. External tools keep their approval settings.

### Models, skills and memory

- Connect a local Google Cloud sign-in to Vertex AI through **Connections**. Choose ordered backups and a worker model for eligible Native chats. Review history sharing before changing models.
- Open **Market** for twelve starter skills, local documents and eight opt-in online sources. Review imported documents before installation. Choose individual agents before use.
- Save private agent notes and optionally search earlier chats for the same agent and project. Review suggested lessons, instructions and skills before keeping them. Export and import templates with optional notes. The Usage page reports Native model calls, reported tokens and skill activity.
- Send a research link on its own for a focused read in Eva Native. Page search, repeated-evidence checks and bounded excerpts help long tasks continue while keeping the full conversation on disk.

### Reliability and installation

- Stop in Eva Native Chat now saves a partial reply, the stopped status, activity and audit entry together. This release bundles SQLite 3.55.0, which includes the [fix for concurrent writes during a WAL reset](https://sqlite.org/wal.html#the_wal_reset_bug).
- While Eva checks this computer for model recommendations, you can type and keep setup options open. Work ignores invalid OMP preset lists instead of offering a model called `- name`.

- Eva Native Chat retries brief outages on the selected account up to twice before a reply starts. It respects provider wait requests and leaves failed prompts ready for review with a short explanation. Stop checks the saved result right away.
- The OpenAI-compatible client now rejects interrupted streams and incomplete tool calls, including errors inside an HTTP 200 response.
- On Windows, Eva retries temporary profile cleanup while OMP releases its native library. Work history stays in the session folder.
- On Windows, right-click Eva in the tray and choose **Add project folder…** to select a folder on another drive. The local `eva project add` command now supports the same folders. Browser and phone access stays inside the home folder. See [Windows projects](docs/projects.md#adding-a-folder-on-windows).
- `eva-d --help` shows how to use the service and exits. A mistyped command now reports an error before opening settings, creating a database or listening on a port.
- The service and Windows tray reject a missing or repeated `--home` path. For a folder named `-demo`, use `--home=./-demo`.
- `eva-evals --version` reports the package version. Each release now runs the packaged programs and offline file checks on all five target platforms.

Live checks included Vertex AI with Google Cloud Application Default Credentials, local and remote browser profiles, and a two-project Native and OMP plan. Provider availability, access and billing depend on the account.

## [0.23.0] - 2026-12-20

### Models and workspaces

- Search presets, subscriptions, local models and API providers in **Models**. Open a choice in Chat with your draft intact or set it as a default for new OMP projects.
- In **Work**, **Start** opens an editable review. Pick a preset, change the main model or thinking level for this session and keep the other roles. Clear **Remember settings for Quick start** or use `--once` to try a different setup without changing project defaults.
- Switch the primary model in an idle OMP Work session with **Switch model** or `eva session model`. The folder, history and other preset roles stay in place. Eva asks before sharing history with a different provider. Pinned accounts stay pinned.
- Create presets and move them between installations with **Transfer setup** or `eva preset export` and `eva preset import`. Review changes before applying them. Existing presets, vendor sign-ins, keys and permissions stay under your control.

### Local models

- Enter a local server port to see the model IDs it offers. Add one to Chat and Work without changing your defaults.
- Search the download library, see memory estimates, check license terms and follow download progress. Start and stop llama.cpp from the same screen. Eva uses its own server’s current key without asking you to paste it.
- After switching a local model, Stop shows the model Eva verified, even if a background status check is still loading.

### Tools and access

- Windows recognizes the [official Pi installation](https://pi.dev/) with Node.js as well as standalone `pi.exe`. Pi Chat uses a private folder, a saved model and only the tools shared with Pi.
- Eva Native can edit a selected local project in **Build** or **Autonomous**. Review changes and commands in Chat. Use **Workers** for up to four read-only assignments and **Think deeply** for a more careful review.
- Choose tools from the prompt, inspect installed skills and MCP servers and save a tool list per folder. In Work, use a ready OMP preset or a shared account. The selected tools stay tied to that model for the session.
- `--yolo` selects Turbo for a project on a computer that already allows Turbo. Vendor permission checks still apply.

### Fixes

- OMP and Pi keep progress updates separate from the answer after a tool call.
- When reviewing a Chat draft in Work, switching between Eva Native and OMP keeps the shared account. Closing the review returns to the original draft.
- **Transfer setup** opens the connection form for missing plugins. The **From transfer** filter keeps the other apps together.
- Retry a failed plugin installation immediately, even while another process is starting.
- The desktop layout uses the window width and remembers the width of the Chat sidebar. The model picker searches large catalogs without creating every result row up front.
- Chat batches streaming updates and keeps your place when you scroll up. Select **Latest** to follow the reply again.
- Chat distinguishes network retries, rate limits and response limits. Live Vertex AI verification remains pending for this release.
- Windows keeps a single Eva tray icon per desktop session. A second service cannot open the same data folder while Eva is running.
- Unavailable presets show why they cannot run. Eva checks the exact provider and model before sending a prompt so OMP cannot silently substitute another model.
- Windows finds native Codex and Claude executables alongside package-manager launchers and can stop a hidden local server.
- SSH forwards on Windows release the calling terminal, reuse a live connection and close the verified SSH process on disconnect.
- Type a task as soon as Work opens. Eva shows the model and account together once the list loads and keeps the selected agent and account when opening a saved folder.
- Local and hosted accounts can share the same CLI connection list. Import preserves role maps and handles YAML lists with no extra indentation.

## [0.22.1] - 2026-12-18

Native Windows system-tray launcher with zero console popups, categorized model and subscription routing, inline model and thinking-effort controls across Chat and Work, full Turbo bypass controls, and non-free OpenRouter model switching.

### Added

- **Native Windows system-tray launcher (`eva-tray.exe`).** Pure-Rust `WINDOWS_GUI` single-instance launcher shipped in Windows release bundles and wired by `eva shortcut`. Supervises `eva-d.exe` silently in the background with a system-tray icon and menu (**Open Eva**, **Models & Accounts**, **Work Sessions**, live status, **Restart Eva service**, and **Quit Eva**), reusing the running instance on repeat launches without flashing terminal windows.
- **Categorized model and subscription catalog.** `/api/local/model-connections`, `/api/local/model-router`, and `/api/local/presets` now return an additive `active_summary` (Active Chat, Active Work, and fallback order) and categorized `catalog` (**Default**, **Subscription**, **OpenRouter**, **Vertex AI**, **Local**) built from sanctioned CLI probes (`omp models --json` and secret-free OMP role defaults) without touching vendor credential files.
- **In-place model switching for saved API accounts.** Added owner-only `PATCH /api/local/model-router/provider/{id}` and a **Change model** dialog with live OpenRouter model browsing and reasoning-effort selection so saved accounts can switch from `openrouter/free` to `openrouter/auto` or any paid model without re-signing in.
- **Inline Model + Thinking Effort controls.** Added searchable categorized **Model** and **Thinking effort** (`Low`, `Medium`, `High`, `XHigh`, `Max`) controls directly inside the Chat composer for OMP and Eva Native, paired Model/Preset + Thinking effort controls in the Work launcher, and Hermes-style provider/group search filtering in custom dropdowns.
- **Bypass all permissions (Turbo) session access.** Added a fourth Work session access mode and explicit armed danger toggle for Turbo hosts (auto-approving all Eva tool prompts inside the session while preserving vendor CLI permission boundaries).
- **Models Hub overview and PC subscriptions panel.** Added the top **Active right now** banner with one-click fallback-order promotion and a **Subscriptions & providers on this PC** panel with one-click **Use in Chat**, **Work default**, and **Link existing sign-in** actions.

### Changed

- **Calm ready-state Chat hero.** Replaced the first-run account card with a minimal centered hero showing the active engine, model, effort, and category pill whenever a ready model or agent is configured.
- **OpenRouter federated login default.** New federated OpenRouter connections default to `openrouter/auto` instead of trapping users in `openrouter/free`, while managed `OpenRouter Free` accounts preserve their free-only safeguard.
- **OMP-first Work launcher and Vertex `xhigh`/`max` support.** Work prioritizes installed OMP presets and live discovered models, clears conflicting pinned API connections automatically when choosing a direct subscription model, and supports `xhigh` and `max` thinking levels on Google Vertex AI lanes.

### Fixed

- **Windows background terminal popups.** Replaced mutually exclusive Win32 creation flags (`CREATE_NO_WINDOW | DETACHED_PROCESS`) with `CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP` and applied `CREATE_NO_WINDOW` across daemon, CLI, MCP stdio, engine, hardware, machine, setup, plugin, sandbox, and Workbench subprocess spawns.
- **Windows `gcloud.cmd` lookup.** Resolved `.exe`/`.com`/`.cmd`/`.bat` shims on `PATH` for Google Vertex AI authentication and doctor checks on Windows.

**Updating a bundle?** [Back up your data and update all shipped tools together](docs/maintenance.md). Restart the daemon (or `eva-tray.exe` on Windows) and run `eva service status`.

## [0.22.0] - 2026-12-18

The release checks caught a Linux test-vault isolation issue and a composer pill label clip before publication. Use 0.22.1 for the changes above.

## [0.21.1] - 2026-12-15

### Added

- **Named accounts and models.** Connect a supported plan through its own agent, or save an API account once and add model and effort choices. Chat and Work show which combinations are available.
- **Project tools.** Pick which plugin tools each agent can use. Install supported browser and Blender tools from Plugins, and review optional DeepSeek computer actions on the host.
- **Task lists.** Review the folder, worker, checks and limits once. Each task needs a verified result before the next starts. Choose **Stop after current** to finish the current task and skip the rest.
- **Watch.** Follow a project or a factory list in Map or animated Studio view. See who is waiting, open the matching run and try the offline replay.
- **Private messaging.** Set up Telegram or WhatsApp Business for read-only chats. Choose allowed projects and optionally share progress counts with `/watch`. Existing Telegram users can keep their bot.
- **Personal templates and memory.** Save reusable prompts, insert them as drafts and opt in to memory by folder. Practice setup with offline checks before sending anything to a provider.

### Changed

- Start in Chat and carry a draft into Work. First steps, folder selection, settings and account setup have simpler layouts on desktops and phones.
- Chat approvals show what they cover. Revoke one permission or clear them all. Moving a chat to a different project clears the old permissions.

### Fixed

- Work session resume and manual conversation compaction now finish reading the request before responding. Previously the app could lose the response when the request arrived in separate parts.

- A pending sign-in keeps newer account choices made in another tab. An unavailable explicit agent or preset now stops the affected launch instead of silently choosing a replacement.
- Undoing a plugin selection restores the original approval choices. OMP refreshes the available tools between turns.
- Failed tasks without a verified receipt point to Runs without guessing which result belongs to the task.

## [0.21.0] - 2026-12-15

The release checks caught an issue before publication. Use 0.21.1 for the changes above.

## [0.20.1] - 2026-12-14

Unified model routing across agents, folder-boundary sandboxing by default, opt-in workspace memory, pasted secrets protection, and a redesigned **Chat · Work · Build** workspace.

### Added

- **Unified Model Router & Account Hub**: **Models** now unifies signed-in vendor accounts (Codex/ChatGPT, Claude Code, OMP, FreeHand), local inference engines, and shared API connections (OpenRouter and OpenAI-compatible providers with vault-backed key injection across harnesses) with one default router, a 3-step provider wizard, per-machine coding agent defaults, and one-click batteries installation.
- **OMP-Style OAuth & Headless Link Relay**: Added loopback OAuth callback relay (`POST /api/local/oauth/relay-callback`) and headless terminal sign-in flows so CLI and browser OAuth sign-ins work seamlessly when headless or remote.
- **Local Models & Inference Engine Hub**: Dedicated **Local Models & Engines** tab exposing engine installation/status, download progress/cancellation, and one-click local server start/stop.
- **Folder-Boundary Sandbox by Default**: Work sessions enforce folder boundaries by default (`folder_sandbox: true`); reading files outside the workspace prompts for **Approve once**, **Allow for this session**, or **Skip** (sensitive credential paths remain blocked from session-wide allowlists).
- **4-Step Build Studio & Embedded Watch**: **Build** pairs a **Factories | Watch | Proof Ledger** workspace with a 4-step studio (*Project & folder → Purpose & planner model → Execution & proof rules → Review & confirm*) and blueprint planning context.
- **Opt-In Global & Folder Memory**: Added privacy-first global and folder-scoped SQLite FTS5 memory (`eva_memory_*` MCP tools and **Settings → Memory & Best Practices**), paired SSH remote folder browsing, optional AWS NeptuneMemory catalog integration, and MIT-licensed `eva-memory-practices` guidance — all off by default until enabled.
- **Pasted Secrets Protection & Broadened Secret Scanning**: Added OMP-style in-memory session secret vaulting (`$$<KIND>_<HEX8>:L$$`) across Chat, Work, and Memory composers, broadened provider/token detection (Google/Vertex `AIza...` & `ya29.`, OpenAI/Anthropic/OpenRouter `sk-`, GitHub, GitLab, Hugging Face, Stripe, AWS, JWT, PEM), local execution tool restore/scrub hooks, and **Settings → Safety & Sandbox** controls (`Auto` / `On` / `Off`, tool restoration toggle, and vault clear).

### Changed

- **Distinct Chat, Work & Build Modes**: Top-left mode switcher switches cleanly between **Chat** (folder-free default layout with pinned threads and collapsible project chats), **Work** (projects, folder sandbox indicator, an enlarged 2-column session launcher, and live **Watch** tab), and **Build** (code factories, embedded watch, and proofs).
- **Modern Surface Tokens & Accessible Controls**: Updated warm obsidian charcoal dark and warm paper light themes, custom themed dropdown popovers, step wizards, an enlarged folder picker dialog with SSH device switching, collapsible sidebar, and categorized **Settings** with left navigation.
- **Humanized Navigation & Copy**: Replaced internal lane/harness terminology in Chat, Models, and Settings with clearer task-focused labels.

### Fixed

- Codex Work and Chat sessions outside a `.git` repository now pass `--skip-git-repo-check` cleanly instead of failing before confirmation.
- Shared OpenRouter/OpenAI-compatible providers sync cross-agent defaults and pass API keys cleanly into OMP Chat/Work and Eva Native sessions.
- Enabling global memory now activates the `global` scope consistently instead of continuing to display `Off`.
- **Windows hardening**: Registered Windows sign-in tasks run `eva-d.exe --home "<dir>"` directly without a `cmd.exe /c` wrapper, desktop shortcuts run `eva.exe open --app --start --home "<dir>"` directly without generating a `wscript.exe` / `Eva-launcher.vbs` script, and all shipped Windows binaries (`eva`, `eva-d`, `wb`, `eva-evals`) embed `VERSIONINFO` metadata and an `asInvoker` application manifest.

**Updating a bundle?** [Back up your data and update all four tools together](docs/maintenance.md). Restart the daemon and run `eva service status`.

## [0.19.0] - 2026-12-14

Choose which account answers your next message. Keep **Agent default** to use your usual setup.

### Added

- Open **Models → Agent sign-ins** to name an existing sign-in or set up a separate profile for Chat and Work. See [requirements for Codex, Claude Code, OMP and FreeHand](docs/agent-sign-ins.md). Your provider sets plan limits and charges.
- When switching agents or accounts in a conversation, review who will receive earlier questions and replies before choosing **Share and send**. **Cancel** keeps your draft. Start a **New chat** to leave earlier messages behind.
- [Build and the CLI](docs/recipes.md) show the existing run ID if you repeat an active task in the same factory and Eva home. Check the last recorded result in **Build → Tasks and runs**.

### Changed

- [Today](docs/today.md) separates questions and approvals in **Needs you** from queued and paused runs in **Waiting**. Run details show estimated costs and available token counts. Missing prices appear as **Unavailable**.
- Choosing a [Work API connection](docs/model-connections.md) in Chat opens a draft for review in Work. Earlier messages and your selected sign-in stay in Chat.

### Fixed

- Restarting or upgrading Eva keeps [memory edits and deletions](docs/api-newer.md#memory-on-first-start-and-after-an-upgrade), even when the original setup files are still present.
- Lost your connection in Chat? Use **Check for reply** to look for a saved answer. If the answer stopped, failed or came back empty, **Review retry** brings the question back as a draft.
- If a local run's plan changes, Eva keeps your draft for review. If delivery is uncertain, select **Check run** to read the latest activity without sending again.
- **Add project** helps you find missing Windows folders on the computer running Eva. In **Plugins**, retry a failed tool check without changing saved permissions.
- Eva Native uses the tools offered by the GitHub plugin and distinguishes pushes, repository updates and published releases.

**Updating a bundle?** [Back up your data and update all four tools together](docs/maintenance.md). Restart the daemon and run `eva service status`. Workbench 1.15.0 refuses [checked replies](docs/commands.md#answer-a-workbench-request) if the request has changed.

## [0.18.1] - 2026-12-13

Choose your coding agent and account separately. Try `/settings Open Today first` in Chat to preview a change before connecting a model.

### Added

- Choose a named OpenRouter Free account with OMP or FreeHand in Work, or review a Chat draft there. Add, check, reconnect and remove accounts under Models. Use `eva work connections` to see them in a terminal. See [the one-file walkthrough](docs/model-connections.md).
- Work can use a specific Eva Native model such as OpenRouter Free for text prompts. The launcher explains how to use project tools in Chat.
- Plugins offers optional free web search through Exa and a Rust browser tool for testing a local web app in a fresh Chromium profile.
- Plugin accounts now have **Select all** and **Clear all** controls for the current tool list. Review the selection and press **Save** to change which tools can run without asking.
- The [settings guide](docs/guide.md) previews appearance, start page and sidebar changes in English or Swedish. Type `/settings` or `/inställningar` in Chat, even before you choose a model.
- [Four starter templates](docs/templates.md#a-first-run-in-english-or-swedish) help you check a new project, review cleanup candidates, compare evidence or draft a skill from examples.

### Fixed

- Work now saves a fast reply as a complete message even when Eva is saving project settings at the same time.
- The Windows installer and setup now print copyable PowerShell commands for the selected installation. Setup explains how to start Eva when sign-in registration fails and reports the safety level in effect. A desktop shortcut keeps its data folder and leaves another copy's shortcut alone.
- First steps offers installed chat assistants such as OMP, shows how to set up OpenRouter Free, and gives commands with actual model names. An installed assistant can take a first question without an Eva Native model.
- Add project shows the home folder Eva browses and accepts Windows paths copied from File Explorer with or without quotes.
- Plugins keeps the selected assistants, explains which services can enforce read-only mode and gives a retry when tools fail to load. New accounts ask before running tools unless you grant permission.
- Windows can start Playwright through npm and find Blender from a pasted installation folder. OMP failures during a turn are visible in Work.
- Editing an older plugin account preserves its FreeHand chat choice. Eva warns before saving a list that would remove hidden tool approvals.
- On Mac, temporary browsers for local checks use an in-memory test keychain to avoid prompting for personal keychain access.
- You can clear a saved optional plugin path, including a Blender installation folder. Saving an unrelated field leaves the path unchanged. Long paths wrap on narrow screens.
- On a new installation, First steps waits if you have already started typing in Chat. A slow model check can no longer close a settings preview.

## [0.18.0] - 2026-12-13

The release check caught a race while saving replies. This tag has no published downloads. Use 0.18.1 or later.

## [0.17.1] - 2026-12-13

Open [Work](docs/work.md) to check what each agent is doing. Sessions with a live agent appear first. Select the preview beside a session to see its current task, queue and any requests. On a phone the preview opens under the session.

### Changed

- Ended sessions fold under each project. Search includes current tasks. Requests remain visible while you filter.
- The project list refreshes session activity while visible. Automatic updates skip Git checks and preset discovery. Use **Refresh** to update project details.
- **System tools** groups models, plugins, packs and computers in the expanded sidebar. Terminal and Settings stay one click away.

### Fixed

- Interrupted and failed sessions no longer count as active. When a tool can resume a conversation, the preview links to the session where you can resume it.

## [0.17.0] - 2026-12-13

Open **Today** to see where work has paused. Follow a question back to its chat, review a plan or check the evidence on a specific revision. Enter `/today` in Chat or run `eva today` in a terminal.

### Added

- [Today](docs/today.md) brings together pending requests, live sessions, recent local runs, proof records and custom routines. Choose **Start here** to open it by default in this browser.
- [Three worked recipes](docs/recipes.md) turn meeting notes into actions, reproduce a reported bug with a regression test and check a release candidate. **Review in Runs** opens an editable draft with the plan review selected.
- [Watch factory](docs/web.md#watch-factory) groups Work, staged runs, outside agents and saved sessions by project. Try a simulated exchange, replay recorded advisor notes and peer messages, or review a terminal handoff.

### Changed

- [Work](docs/web.md#work) keeps questions and approvals visible while you search or filter sessions. In [Build](docs/web.md#factories), filter proofs by result and expand a record to see the checks.
- Chat shortcuts open the relevant view without calling a model. Search Settings by name or description. The site includes a sample review and a setup guide.
- The [CLI](docs/commands.md#eva-today) and web app use compact read-only summaries. The web app fetches proof and schedule details only when you open those sections of Today.

### Fixed

- Blank template answers use the default or identify a missing required value. Editing an answer clears the old preview. Links open the selected recipe in both the working app and sample preview.
- The default chat requests only its own questions. Empty history groups no longer appear as incomplete lists to screen readers.

## [0.16.0] - 2026-12-12

Eva opens directly in the current web interface. Workbench 1.14.0 adds two options for automated jobs that need to stop when checks fail.

### Added

- Use `wb batch tasks.json --require-check --require-success --json` to require checks and a successful result for every task. An empty batch also fails. With `wb prove --require-solved`, an unsolved case returns a failing exit code and saves the comparison for review. See [Checking a batch in automation](docs/parity.md#checking-a-batch-in-automation).
- Set memory, CPU and process limits for the standalone Compose service. Its defaults are 6 GiB of memory, one CPU and 512 processes or threads. See [Container limits](docs/hosting.md#budget-for-a-standalone-container).

### Changed

- Opening `/` takes you to `/app/`. Existing bookmarks keep their route, and updated scripts and styles get fresh URLs after upgrades. If you used the retired dashboard, you may need to [sign in once](docs/web.md).
- Each proof suite runs in a fresh directory with the original tests. Workbench checks that every expected result was reported and accounts for Linux cgroup v2 memory limits before starting work.
- The release workflow checks the workspace, a Linux bundle and container isolation before building the five downloadable bundles and both image architectures.

### Fixed

- A paused or blocked task keeps dependent tasks on hold. After resolving the issue, queue the remaining work again.
- [Phone pairing](docs/phone.md) on Linux can offer a local address first when a VPN captures the default route. Eva only adds a fallback when it can verify a single active physical network connection.

## [0.15.1] - 2026-12-09

Work sessions you can leave running, safe defaults that stay out of your way, and FreeHand that really switches to your ChatGPT plan.

### Added

- **Sessions survive an Eva restart or update.** Open Work sessions now show as **interrupted** instead of silently dying. Press **Resume**, run `eva session resume <id>`, or just send a message: Eva relaunches the coding tool on the same conversation (OMP `--session-id`), so the agent still knows what it was doing. Approvals that were waiting are marked expired. New `POST /api/local/work-sessions/{id}/resume`. See [docs/work.md](docs/work.md).
- **FreeHand moves to your ChatGPT plan when Gemini reaches its limit.** With a ChatGPT sign-in in FreeHand, Eva switches the connection and tries the message again once (only if no step had run yet; otherwise it asks you to send it again). Turn it off with `[freehand] switch_on_limit = false` or in **Settings**. It never switches back on its own.
- **Questions with forms.** When the agent asks for several values at once (a remote, a branch, a push mode), web, CLI and the iPhone app show real fields. Answer from the CLI with `eva session answer <id> name=value …`.
- **A guide to Work sessions:** [docs/work.md](docs/work.md) explains Chat versus Work versus Build, trust modes, approvals, queue/steer/interrupt, resume and the sandbox.

### Changed

- **Experienced engineer is the default at Balanced, and it judges the real command.** Eva reads the bare command out of the coding tool's approval dialog and checks every part of a chained command. Inside the project the agent edits, tests, builds and commits on its own. It asks before pushing, deleting folders (build output and caches excepted), `sudo`, installs from the internet, network writes, reading secrets, deploys, and anything outside the project. Commands Eva cannot read in full always ask. **Ask for changes** now runs recognised tests and builds on its own instead of asking before every command. See [docs/safety.md](docs/safety.md#work-session-policy-engine).
- **Long sessions open at the newest output.** The web page, CLI and app load the latest 300 events with **Show earlier** for older ones; finished messages are stored whole instead of as thousands of fragments.
- **A calmer Work screen.** Plain-language steps ("Ran `python3 test_notes.py`", "Edited notes.py"), automatic approvals folded into one grey line, approval cards that lead with what will happen, status that updates live, and one sentence at the top of Chat, Work and Build saying what each is for.
- **`eva session allow` and `deny` need no ids** when only one request is waiting; `eva session ls` uses plain words (working, needs you, interrupted, failed).
- **The needs-you list carries the command and the question**, so phone and web can act without opening the session.

### Fixed

- **Switching FreeHand to ChatGPT works.** Eva wrote the model `gpt-5.1`, which ChatGPT plans reject; it now reuses FreeHand's own ChatGPT connection and lets FreeHand pick its default model. Switching back restores the Gemini settings exactly.
- **"Allow for this session" no longer lets the coding tool skip Eva.** Eva used to pass OMP's own session grant on, so later risky steps (even force pushes) were never checked. Eva now keeps the grant itself.
- **A coding tool that crashes shows as failed, with the reason**, instead of "ended"; its process is cleaned up.
- **Status no longer gets stuck** on "Running" after a turn, after a refused message, or during OMP's own pauses; a message queued after an error is no longer dropped; two open browsers no longer miss each other's approvals.
- **Coding tools start under the background service** when they live in `~/.bun/bin` or `~/.local/bin`.
- **The sandbox hides Eva's own folder** (secrets and the control socket) and lets OMP write its own data, so it can start and resume inside it.
- **Coding tools never receive Eva's sign-in token** in their environment.
- **On Windows, paths like `/tmp/x` count as outside the project**, so Experienced engineer asks before writing there.
- **Reading a project's Git status cannot run a program** set up by that project (`core.fsmonitor` is off for Eva's reads).
- **The web terminal refuses unknown sessions before logging anything.**
- **Release gates pass on machines that run a local page reader.**

## [0.15.0] - 2026-12-08

### Added

- **Persistent daemon-owned Work Sessions and pure-Rust OMP RPC-UI v2 client (`#/work`, `eva work`, `eva session`).** Replaces manual tmux tabs with background interactive sessions owned by `eva-d` and persisted in SQLite (`work_sessions`, `work_session_events`, `work_session_profiles`) with Bearer-authenticated SSE replay (`GET /api/local/work-sessions/{id}/events?after=seq`), surviving browser reloads and disconnects. Supports **Oh-My-Pi (OMP)** via a pure-Rust `--mode rpc-ui` JSONL v2 client (`negotiate_protocol: 2`, `set_event_filter: delta`, `set_ask_dialog: true`, 64 MiB `rpc_chunk` reassembly, `modelPresets`, `--advisor`, live todo checklists, mid-turn `queue`/`steer`/`interrupt`, and keyboard-navigable question cards), persistent **Microsoft FreeHand** ACP sessions, **Claude Code**, **Codex CLI**, and **Eva Built-in**. New CLI commands: `eva preset list`, `eva work`, `eva work start`, and `eva session ls|show|attach|send|queue|steer|stop|answer|allow|deny|end`. Health feature: `work_sessions`. See [docs/web.md](docs/web.md#work) and [docs/commands.md](docs/commands.md#eva-work).
- **Rule-3 Policy Engine for Work Sessions.** Runs OMP under `--approval-mode always-ask` and evaluates every structured tool approval through Eva's own Policy Engine (`strict`, `ask`, and `experienced_engineer`), strictly capped by the computer's `eva-worklevel` ceiling (`Safe`, `Balanced`, `Turbo`) without ever passing vendor permission-skip flags (`--yolo`, `--dangerously-skip-permissions`, `--dangerously-bypass-approvals-and-sandbox`). Irreversible actions — including `git push --force`, `rm -rf` outside the project folder, deployments, destructive SQL, `kubectl delete`, and outbound sends — always pause for explicit human approval even under `experienced_engineer`.
- **Opt-in per-project OS Sandbox (`bubblewrap` on Linux, Seatbelt `sandbox-exec` on macOS).** Off by default; toggle per project in **Work -> Options**, **Projects**, or via `eva project add --sandbox` / `eva project sandbox <project> <on|off>` (`PATCH /api/local/projects/{id}` with `sandbox_enabled`). When enabled, wraps harness commands so writes are restricted to the project folder, private `/tmp`, and existing non-secret harness runtime subdirectories while hiding `~/.ssh`, `~/.aws`, and `~/.gnupg` and keeping vendor credentials read-only. Always fails closed (`409 sandbox_unavailable`) if no supported OS backend is installed (including on native Windows). See [docs/safety.md](docs/safety.md#per-project-os-sandbox) and [docs/projects.md](docs/projects.md#per-project-os-sandbox).
- **Proof-checking Software Factory pipeline and Proof Ledger (`wb 1.13.0`, `eva-factory`, `#/factories`).** New `--proof-verify`, `--proof-require-artifacts`, `--proof-url <loopback>`, `--proof-fresh-verifier`, and `--proof-protected <glob>` flags on `wb run` (and matching `proof:` block in factory recipes and the Create Factory wizard). Writes immutable `proof.json` bundles (`schema_version: 1`) bound to `candidate_sha`, validates diff scope and protected paths, detects deleted or skipped tests, captures optional loopback headless Chromium screenshots/console evidence, optionally calls Eva's fresh-context verifier (`POST /api/evidence/check` over `eva.sock` without author transcripts), and strictly reports `verified`, `unproven` (amber — never faked green), or `failed`. Surfaced via `GET` / `POST /api/local/proofs` (health feature `proofs`) and the **Proof Ledger** panel in Build.
- **Interactive Server Folder Picker for Software Factories.** Create Code Factory and Import Existing Folder drawers in **Build** now include **Browse folders…** backed by the server folder picker (with one-click registered project chips and live home-folder browsing), fixing folder selection on remote servers without typing paths by hand.
- **FreeHand connection switcher and Rule-3-safe remote ChatGPT sign-in relay.** New CLI commands `eva freehand switch <connection-or-provider>` and `eva freehand callback <loopback-url>`, plus `POST /api/local/freehand/connection` (`freehand_connection_switch`) and `POST /api/local/freehand/callback-relay` (`freehand_callback_relay`) surfaced in Settings. Switching acquires `$FREEHAND_HOME/config.lock`, syncs the outgoing connection back to `connections[id].config`, clears all 12 stale provider-specific top-level settings so Vertex AI `api_base`/`auth` never bleed into ChatGPT, and invalidates stale ACP session records. Remote ChatGPT sign-in relays strictly validated `http://127.0.0.1:<port>/auth/callback?...` URLs on the server without reading, copying, storing, or logging vendor tokens.
- **Server-side Chat turn cancellation (`POST /api/dots/{id}/stop`).** Stops an active streamed Chat turn cleanly on the server (`chat_stop` health feature) instead of only aborting the browser fetch.

### Changed

- **Always-visible three-space navigation (`Chat`, `Work`, `Build`) and lean Chat composer.** Separates everyday conversation (**Chat**, works with or without a project, single-row composer with `[Project ▾] [Agent ▾] [Open in Work →] [Send/Stop]`), live interactive coding sessions (**Work**, with a live "Needs you" badge and side pane), and repeatable proof-checked pipelines (**Build**), with `Ctrl+K` quick jump across spaces, projects, and active sessions.
- **Secret-free OMP and FreeHand preset discovery (`GET /api/local/presets`).** Discovers OMP `modelPresets` and CLI capabilities (`--preset`, `--advisor`, `--mode rpc-ui`, `--approval-mode`, `--session-id`) alongside FreeHand connections and existence-only credential readiness checks (`.is_file()` only, never reading `auth.json` or `models.yml`).
- **Workspace dependency hygiene.** Deduplicated `webpki-roots` (`1.0`) and `uuid` (`1.29`) in `crates/wb/Cargo.toml`.

### Fixed

- **FreeHand ChatGPT provider mapping and nested connection discovery.** Fixed `--provider openai-responses` CLI flag handling, nested `connections[cid].config` inspection, and default empty-config `OpenAI` connection readiness reporting when `~/.freehand/auth.json` is absent.
- **Phone viewport responsiveness and small-screen hero layout.** Fixed narrow mobile header overflow, bottom bar positioning, and mobile composer clearance across Eva Web (`320px`–`390px`) and the project landing site (`site/styles.css`).
- **OMP multi-step turn tracking and session title formatting.** Intermediate OMP `turn_end` tool boundaries no longer flip a running Work Session to `idle` prematurely before assistant output and queued follow-ups finish, and auto-generated session titles truncate on word boundaries with `…`.

## [0.14.0] - 2026-12-07

### Added

- **Native Microsoft FreeHand harness and connected daemon agents in Chat.** Pick which agent answers right above the Chat composer: **Eva Native**, **FreeHand** (ACP stdio primary with `-p - --json` NDJSON fallback), **Oh-My-Pi (OMP)**, **Claude Code**, **Codex CLI**, and **Antigravity** (with **Pi** also available for Workbench runs). Live readiness dots show which agents are installed and ready, and an agent that still needs sign-in offers a one-click link to the Web Terminal. All CLI agents run with safe vendor flags only (plan mode uses read-only/plan flags; permission-skip flags are never passed), and vendor sign-ins stay with each vendor's own tool. FreeHand supports **Google Vertex AI (gcloud ADC)** (`freehand login vertex --default`), ChatGPT/OpenAI, Anthropic, GitHub Copilot, and isolated local OpenAI-compatible models under `<EVA_HOME>/freehand-local` (with thinking extras and zero reads or writes to `~/.freehand/auth.json`). Settings (`GET`/`PUT /api/settings/harness`, `POST /api/local/freehand/install-batteries`) expose `available_agents`, `wb_options`, `freehand`, and `local_lanes`. Health feature: `freehand`. See [docs/models-and-lanes.md](docs/models-and-lanes.md#connected-agents-and-freehand) and [docs/web.md](docs/web.md#chat).
- **Pure-Rust FreeHand batteries, safety hook, and Eva MCP servers.** New CLI commands `eva freehand setup`, `eva freehand status`, `eva hook freehand-pre-bash`, and `eva mcp serve`, alongside the authenticated Streamable HTTP MCP endpoint `POST /api/local/mcp` (`mcp_server` health feature). Installs 5 embedded skills (`eva-workspace`, `eva-plan-and-ask`, `eva-verify-and-ship`, `eva-context-hygiene`, `eva-plugins`), 5 slash commands (`/plan`, `/verify`, `/eva-runs`, `/eva-sync`, `/eva-plugins`), and the `pre_bash` safety hook into `$FREEHAND_HOME` without touching `auth.json`. `POST /api/local/mcp` exposes 16 Eva workspace, plugin, question, checklist, web, memory, run, and artifact delivery tools (`eva_ask_user`, `eva_todo_update`, `eva_projects_list`, `eva_runs_list`, `eva_runs_start`, `eva_memory_search`, `eva_memory_remember`, `eva_spaces_save`, `eva_web_read`, `eva_web_search`, `eva_skills_list`, `eva_skills_read`, `eva_send_file`, `eva_plugins_list`, `eva_plugin_load`, `eva_plugin_call`); `eva mcp serve` exposes 14 tools over stdio (including `eva_runs_reply`). See [docs/commands.md](docs/commands.md#eva-freehand) and [docs/api-newer.md](docs/api-newer.md#eva-mcp-server).
- **`Freeform` execution mode and inline quick-run launcher in Chat.** Four chat modes live directly above the composer: **Chat** (conversation and quick help), **Freeform** (lightweight all-batteries-included autonomous execution that explores, uses tools and plugins decisively, tracks progress, asks only for meaningful choices, and drives to a verified conclusion), **Plan** (read-only planning and clarifying questions), and **Build** (full editing and Workbench handoff). Next to them, **Start run…** opens an inline `wb new`-style quick-run launcher exposing `explain-loop`, `sdlc`, and `direct` workflows along with connected agent and local-model profiles. Launching a run with no project or folder selected automatically provisions a valid Git scratch repository at `<EVA_HOME>/workspaces/scratch`. See [docs/web.md](docs/web.md#chat) and [docs/who-does-the-work.md](docs/who-does-the-work.md#which-folder-a-run-works-in).
- **Interactive multi-question prompts and live checklists (Web Chat and CLI).** Native `ask_user` and `update_todo` tools in `eva-harness`, with pure-Rust normalizers for OMP classic `ask`, OMP 19.x HTML-form `ask`, and Claude Code `AskUserQuestion`. Renders interactive single- and multi-select question cards inside Web Chat (`GET /api/questions`, `POST /api/questions/{id}/answer`, health feature `questions`) and numbered interactive prompts in `eva chat`. See [docs/web.md](docs/web.md#interactive-questions-and-inline-images) and [docs/api-newer.md](docs/api-newer.md#interactive-questions).
- **Inline images, zoom lightbox, and safe artifact delivery in Web Chat.** Authenticated `GET /api/files/artifact?path=...` serves generated images and files from confined roots (`<EVA_HOME>/blender-workspace`, `<EVA_HOME>/artifacts`, `<EVA_HOME>/workspaces`, `<EVA_HOME>/mcp-cache`, `<EVA_HOME>/uploads`, registered project folders, and the system temp folder), rejecting `..` traversal, dotfiles/hidden directories, and secret filenames, with a 25 MiB cap (`413`), `X-Content-Type-Options: nosniff`, `Cache-Control: no-store`, and `Content-Security-Policy: sandbox` plus `Content-Disposition: attachment` for SVGs and non-inline files. Web Chat hydrates inline artifact images via authenticated `data:` URLs compatible with Eva's strict CSP (`img-src 'self' data:`), opens a full-resolution lightbox dialog on click, and triggers authenticated file downloads. `send_file` (which also resolves relative filenames in `blender-workspace` and `artifacts`), the `eva_send_file` MCP tool, and automatic turn-level image detection deliver visual outputs directly in Web Chat even when Telegram is not configured. See [docs/api-newer.md](docs/api-newer.md#safe-artifacts) and [docs/web.md](docs/web.md#interactive-questions-and-inline-images).
- **Interactive Web Terminal (`#/terminal`).** New pure-Rust PTY crate (`crates/eva-terminal`) backing `/api/local/terminal/*` and `GET /ws/terminal/{id}` (`terminal` health feature), with single-use 15-second WebSocket attach tickets, anti-CSWSH `Origin` checks, a default cap of 4 concurrent sessions, 30-minute idle reaping, environment sanitization, working-directory validation, and audit logging (`terminal_opened`, `terminal_attached`, `terminal_closed`, `terminal_expired`, `terminal_rejected`). Includes 10 safe quick-command presets: `shell`, `freehand-login-chatgpt`, `freehand-login-anthropic`, `freehand-login-openai`, `freehand-login-copilot`, `freehand-login-vertex`, `freehand-status`, `freehand-doctor`, `eva-plugins-list`, and `eva-doctor`. See [docs/web.md](docs/web.md#web-terminal) and [docs/api-newer.md](docs/api-newer.md#web-terminal).
- **Session-scoped "Allow for this chat" approvals.** Pending approval cards for repeatable tools — plugin tools (such as Blender Python execution), concrete non-shell commands (such as `cargo`), file writes (`write_file`), file edits (`edit_file`), and sending files (`send_file`) — now offer **Allow for this chat** (`allow_session: true` or `scope: "session"` on `POST /api/approvals/{id}/decide`, plus a matching Telegram inline button). Allowances are scoped strictly to that chat thread (`GET` and `DELETE /api/dots/{dot}/session-allows`, health feature `session_tool_allows`, audit action `approval_session_allowed`), can be reviewed and reset in one click from Chat, and are never offered for broad shells (`sh`, `bash`, `zsh`, `cmd`, `powershell`, `pwsh`), privileged or destructive commands (`sudo`, `rm`, `dd`, `mkfs`, `chmod`), Workbench run launches, unattended routines, or read-only backup lanes. See [docs/safety.md](docs/safety.md#allowing-a-tool-for-one-chat) and [docs/api-newer.md](docs/api-newer.md#session-scoped-tool-approvals).
- **Inline Web UI plugin management and new CLI plugin commands.** Add, edit, remove, test readiness, and toggle per-tool allowlists for plugin accounts directly in the Plugins view (`POST /api/local/plugins/accounts`, `PUT`/`DELETE /api/local/plugins/accounts/{account}`, `POST /api/local/plugins/accounts/{account}/test`, `GET`/`POST /api/local/plugins/{account}/tools`, health feature `plugin_crud`). New CLI commands `eva plugins enable <account> <harness>`, `eva plugins disable <account> <harness>`, and `eva plugins test <account>`. On headless servers without an OS credential vault, plugin secrets fall back cleanly to an owner-only (`mode 0600`) `<EVA_HOME>/plugin-secrets.json` file, separate from `integrations.json`. See [docs/plugins.md](docs/plugins.md).

### Changed

- **Unified `~/.eva-runtime` data directory across CLI and daemon.** `eva` now defaults to `~/.eva-runtime` (matching `eva-d` and `eva-control`) when `EVA_HOME` is unset, keeping a backward-compatible fallback to `~/.eva` if only `~/.eva` already holds plugin or machine stores.
- **Upgraded specialist agent prompts and live onboarding.** Built-in daemon agents (`Eva`, `Forge`, `Dispatch`, `Scout`, `Sentinel`) receive tailored specialist prompt directives dynamically without overwriting custom saved instructions. **First steps** and the empty **Chat** view now show a live readiness strip (Models, Connected Agents, Plugins, Web Terminal) and 4 one-click starter flows (*Render a 3D scene*, *Plan with choices*, *Run a Freeform task*, *Inspect connected plugins*).
- **Workbench FreeHand profiles.** `wb` recognizes `freehand`, `freehand-chatgpt`, `freehand-claude`, `freehand-copilot`, and `freehand-local` profiles.

### Fixed

- **Transparent plugin auto-loading and relative artifact resolution.** Calling `use_plugin_tool` in Eva Native now automatically loads the plugin account if it was not loaded earlier in the turn, and remembers approved plugin tools cleanly within the turn. `send_file` resolves relative filenames inside `<EVA_HOME>/blender-workspace` and `<EVA_HOME>/artifacts` as well as the chat workspace.
- **Fresh `/app/` assets and legacy hash routing.** `/app/` HTML, JS, and CSS assets now send `Cache-Control: no-store` so browsers and proxies do not serve stale scripts after an upgrade. Opening a legacy `/#<route>` hash (such as `/#/terminal` or `/#/plugins`) automatically redirects to `/app/#<route>` while keeping `/` and `/#/inbox` working on the older dashboard.
- **Chat mode persistence, FreeHand streaming spacing, and ordered lists.** Clicking a mode pill in Chat persists `chat_mode` immediately, FreeHand ACP chunks keep clean spacing across tool calls, and Markdown ordered lists preserve their starting number.

## [0.13.0] - 2026-12-07

### Added

- **Change a run's folder and agent before you approve it.** When a chat asks to start a Workbench run, its approval card in the web interface now has a **Folder** choice (the folders a run may start in) and an **Agent** choice (the agents installed on the server), both set to what Eva picked, and a line that says where the run will start and with which agent. Approve, and the run starts there with that agent; the task and the workflow stay as the card showed them, and the decided card shows the final folder and agent. The server checks both before anything is decided: a folder runs may not start in, an unknown agent or one that is not installed is refused in plain words, the card keeps waiting and nothing starts. Under Antigravity only the agent cannot be changed, and the card says so. New: `run` (folder, agent, workflow, route rule) in the card's `action_payload_json`, and an optional `overrides` object (`repo`, `profile`) on `POST /api/approvals/{id}/decide`, accepted only for a waiting `start_workbench_run` card. Audit lines `approval_run_changed` and `approval_run_change_refused`. Feature flag `run_approval_changes`. Clients that send no `overrides` (the iPhone app, the older dashboard, the message bot) work as before. See [docs/who-does-the-work.md](docs/who-does-the-work.md#changing-the-folder-or-the-agent-before-you-approve) and [docs/api-newer.md](docs/api-newer.md#approving-a-run-with-another-folder-or-agent).
- **Project folders are run folders.** The folder of a project that is switched on, and every folder inside it, is now a folder a run may start in, from every place a run can be started. `GET /api/workbench/route` lists it in `run_folders` with the new kind `project`, and the **New run** form shows it marked "project". No setting and no restart: a project counts from the moment it is added or switched on. A switched-off or removed project does not count, and links and `..` are followed first as for every other run folder. See [docs/projects.md](docs/projects.md#project-folders-are-run-folders).
- **Docs: using Eva as a server from your laptop.** [Run Eva on a server](docs/server.md) now also covers working from the browser (starting runs, answering them, approving a chat's request with the folder and agent you choose), the folders a run may start in, and what to do before upgrading from 0.11. The README describes the server features, and the maintenance guide points to the upgrade note.

### Changed

- **A chat in a project starts its runs in the project's folder.** When a chat that belongs to a project asks Eva to start a Workbench run without naming a folder, the run now starts in the project's folder instead of `[workbench] default_repo`, with both chat engines. In such a chat, a job that only looks like a one-off also stays in the project folder instead of going to the scratch folder. A folder the chat names, the scratch folder asked for by name, and chats in no project work as before. A chat in a switched-off project gets a plain note instead of a run. The `start_workbench_run` tool tells the model so.
- The sentence for a folder runs may not start in now names project folders too: "Eva starts runs only in her default folder, the scratch folder, the folders of projects that are switched on, and the folders listed under `[workbench] run_folders` in eva.toml. Add … to that list and restart Eva, or add it as a project."

### Fixed

- **Archiving runs no longer empties the run list.** `wb list`, `wb status`, `wb inbox` and Eva's Runs page read the most recently changed runs and then hide the archived ones. Archiving counts as a change, so after archiving many runs at once every place on the page went to an archived run, and the list showed nothing, even though the other runs were all there. Archived runs now come last, and `wb list --filter archived` reads only archived runs. A run whose time was stored as text, as a hand edit of the run list can leave it, is now read and sorted by that time instead of always coming first or being skipped.
- **The older dashboard shows a chat's approval in the chat.** When a chat turn on the older dashboard (`/`) asks for your approval, for example to start a Workbench run in `demo-repo`, the card now shows in that chat, not only in **Inbox**, where it could wait unseen until the time ran out. It shows what the step will do (the same text as in Inbox), how long is left before no answer counts as no, and **Approve** and **Deny**, which decide it through the same `POST /api/approvals/{id}/decide` as Inbox. The card scrolls into view, the tab title shows `Waiting for your approval`, and the page's notifications for new approvals are used (no new permission request). Once the card is decided, there, in Inbox, anywhere else, or by the time running out, it shows the outcome and its buttons go away; it stays above the reply until the page is reloaded. Only an approval asked for by that chat's own turn shows there. The details of a chat approval now carry `expires_at`, when no answer counts as no, which the older dashboard's Inbox shows as **Counts as no after**, and its confirmation for such a card now says that approving lets the chat run the step instead of saying that nothing runs. See [docs/safety.md](docs/safety.md#where-the-card-shows).

## [0.12.0] - 2026-12-07

### Added

- **`eva setup --server`: a server you use from another computer, in one command.** After the usual setup steps it writes `[server].bind = "0.0.0.0:<port>"` to `eva.toml`, restarts Eva, waits until it answers, and then prints the one-time link of `eva connect` and waits for the browser. Before, that took `eva setup`, `eva serve lan --apply`, `eva service restart` and `eva connect`. The plan and `--dry-run` show a `Server:` line that says Eva will listen on every network address of the computer, that anyone who can reach the port still needs the sign-in token or a one-time link, and that plain `http://` on a home network is not encrypted. `--port` picks the port; a port that another program uses is refused before anything changes. Run again on an install that exists, it keeps `eva.toml`, the token and the start-up unit and only changes the listening address, restarts and prints a new link. Without a start-up unit (a new install with `--no-autostart`) it writes the address and prints the command that starts Eva, then `eva connect`. `--json` makes no link and adds a `server` part without the token. When Eva itself started the command, it refuses. See [docs/server.md](docs/server.md).
- **`eva connect`: connect the browser on another computer with a one-time link.** When Eva runs on a server, `eva connect` there prints a link for each address the server can be reached at, and the code by itself. Open the link in the browser on your laptop and press **Connect this browser**, or paste the code into the sign-in box, which is now called **Access token or one-time code**. Nobody has to copy the sign-in token by hand. The link works once and for 10 minutes, and its code is in the part after `#`, which the browser does not send when it opens the page; the page takes it out of the address bar at once and sends nothing until you press the button. `--url` adds an address (the same saved list as `eva phone`), `--no-wait` prints and exits, `--json` prints one document without the token. When Eva listens only on the computer itself, the command says how to change that and exits with code 2. See [docs/server.md](docs/server.md).
- **Start a run from the web interface.** The Runs view has a **New run** form: pick a folder on the server (your main project, the scratch folder, or a folder listed under `[workbench] run_folders`, and optionally a path inside it), type one task, choose **Look into it and ask me first** or **Make the change**, and start. The agent is Eva's first pick unless you choose another installed one. The form uses the existing `POST /api/wb/launch`, as the assistant Eva, so the same permission check and audit line apply. Shown when the daemon lists the new feature flag `run_start`. See [docs/web.md](docs/web.md#starting-a-run).
- **Answer a waiting run from the web interface.** A run that waits for you now shows what the agent wrote (**Plan and questions**) and a reply box. **Reply** sends your answer for another round in which nothing is changed; **Reply and do it** asks once more, then tells the agent to go ahead. New route `POST /api/runs/{id}/reply` with `{"text": "...", "execute": false}`: it checks that the run exists and is waiting, checks the assistant's permission to start runs, runs `wb reply <id> [-x] -- <text>` (a reply that starts with `-x` stays text), and writes an audit line. Feature flag `run_reply`. See [docs/api-newer.md](docs/api-newer.md#replying-to-a-run).
- Docker: set `EVA_PORT` to choose the port. The container writes it to `eva.toml` at start and its health check follows it.
- `deploy/docker/compose.server.yml` and `deploy/docker/server-up.sh`: run Eva in Docker as your own user with your home folder, so she can use the tools already installed there. See [docs/hosting.md](docs/hosting.md#use-the-tools-already-installed-on-the-server-server-mode) for what this gives up.
- `[workbench] run_folders` in `eva.toml`: more folders a run may start in. See [docs/who-does-the-work.md](docs/who-does-the-work.md#the-folders-a-run-may-start-in).
- `GET /api/workbench/route` also answers `run_folders` (the folders a run may start in) and `run_profile` (the agent a run started now would use). `GET /api/runs/{id}` answers `plan` for a waiting run: the plan or question the agent wrote.
- `POST /api/local/phone/pair` takes an optional `"for": "browser"` and then also answers `for` and `browser_links`; `GET /api/local/phone/pair` says what a waiting code is for (`waiting_for`) and what connected last (`last_claim.kind`). A browser is written to the audit trail as `browser_paired` and is no longer called a phone in `eva phone status` or in Settings. The request and the answer of `POST /api/pair/claim`, and the link the iPhone app scans, are unchanged.

### Changed

- **Eva starts runs only in folders you allow.** A run now starts only in `default_repo`, in the scratch folder, in a folder listed under the new `[workbench] run_folders`, or in a folder inside one of those. Before, a run could be started in any folder on the server. Links and `..` are followed before the check, and the run is started in the real path that was checked. The rule holds for every way of starting a run: chat, the message bot (`/wb`), recordings, `POST /api/wb/launch`, the older dashboard and `POST /api/wb/swarm`. For any other folder nothing starts and Eva says which setting to change. If you start runs in folders other than your main project, list them under `run_folders` and restart Eva. Factories keep their own folder and are not affected. When `default_repo` (`"."` unless set) is the home folder or the root of the disk, as it is for a service started there, only that folder itself is allowed, not the folders inside it.
- `POST /api/wb/launch` and `POST /api/wb/swarm` answer a folder that is not allowed with `403` and `code: "folder_not_allowed"`, and a folder that does not exist with `422` and `code: "folder_not_found"`, instead of passing the folder to `wb`. The permission refusal of `POST /api/wb/launch` now carries `code: "policy_denied"`. `"repo": "scratch"` means the scratch folder on these routes too.

### Fixed

- Runs and factories on another computer are now listed with the key Eva paired with. Before, a computer paired only with Eva's key passed `eva machines check`, but its runs could not be listed.
- `eva doctor` now reports the page-reading service Eva's chat uses (`[web]` in `eva.toml`) as well as the one `eva chat` and `eva run` use (`settings.toml`), and says which is which. `eva settings set web.reader_url` now says which programs it changes.
- **A wb inside a container no longer stops a run that is still working outside it.** Commands that list or watch runs, such as `wb list` and `wb status`, mark a run `stopped` ("Worker process exited unexpectedly") when its worker process is gone. A wb in a container that shares your home folder also shares the list of runs, but it cannot see process ids from outside the container, so it took a working run for a dead one and stopped it. On Linux each run now records which PID namespace its worker is in, and wb only cleans up runs recorded in its own. A dead run recorded elsewhere stays `running` until a wb in that same place sees it, or you put it away with `wb archive <id>`; wb does not guess from how long a run has been quiet, because a long step is quiet too. Runs recorded by older versions, and runs on Windows and macOS, are handled as before. An older wb can share the same run list with this one and keeps working, but it still has the old fault, so update every copy. `wb status --json` shows the new field as `pid_ns`.
- **A clean-up command in the planning step no longer ends a run as "blocked".** At the Balanced level (wb's default), when the planning step ran a command on the risky list, such as `rm -rf` on a scratch folder outside the work copy, the run ended as `blocked` and looked failed, although its full answer was stored. It now waits at the plan pause (`awaiting_approval`). The pause, `wb status`, `wb inbox` and `wb attach` name the command and say that it already ran and nothing was undone. Approving means what approving the plan always means; a reply asks for another planning pass, and a later pass shows only what that pass ran. A workflow that builds without waiting for the plan waits there too in this case. A forbidden command, the Safe level and `dark` mode still stop the run, and `/tmp` is no exception to the list.
- **A reply no longer starts or approves a run that a safety check stopped or holds.** `wb reply <id> <text>` without `-x`, and `wb resume <id> --reply`, were taken as an approval on a `blocked` run and started its build; at the pause for a safety finding after the build they approved the finding and delivered. On such a run a reply now never starts the build and never delivers: it is refused with the reason, or, for a run that can go back to the plan pause (see below), it asks for another planning pass. `wb switch` is refused on such a run. Typed text in `wb attach` no longer follows up a run that a safety check stopped, a mailed reply is skipped for a run that waits for approval of a finding, and `wb stop` on a stopped run does not make it startable by a reply. Only `--approve`, `wb approve` or `wb reply -x` approve.
- **A run stopped while planning for a forbidden command, or at the Safe level, cannot be approved.** `wb approve` and `wb resume --approve` on such a run started its build as if nothing had happened. They are now refused; `wb retry <id>` starts the run again from the beginning. This holds for runs stopped from this version on: an older wb did not record that a stop came while planning. Planning passes after a reply are now checked for forbidden and risky commands as well; before, only the first pass was.
- **Runs that an older wb blocked for a risky planning command have a way forward.** `wb resume <id>` with no other option puts such a run back at the plan pause, with the command shown, and starts nothing; `wb status <id>` says so. From there you reply or approve as at any plan pause. The same works for a run that `dark` mode stops for this reason from this version on.

## [0.11.3] - 2026-12-07

### Added

- **A scratch folder for jobs that belong to no project.** A one-off job started from chat, such as a picture, a 3D scene or a quick experiment, now runs in Eva's scratch folder instead of your main project, and Eva says so in the chat. The folder is `~/eva-scratch` unless `[workbench] scratch_repo` in `eva.toml` names another one, and Eva creates it the first time she needs it. Work that names a folder, and work on your main project, runs where it did before. See [docs/who-does-the-work.md](docs/who-does-the-work.md).

## [0.11.2] - 2026-12-07

### Added

- **The finished notice offers the pictures a job made.** When a job Eva started finishes and Telegram is set up, Eva looks at the pictures the job made in its folder (png, jpg, jpeg or webp up to 10 MB, newest first, at most 4) and asks once, with one card that lists their names and sizes, whether to send them. On Telegram the buttons say "Send them here" and "No thanks". Saying yes sends them as photos to you on Telegram, after checking each one again; saying no sends nothing. Nothing is uploaded without your yes. Private folders and secret-looking file names are left out, as for `send_file`. Card kind `send_job_pictures`. See [docs/who-does-the-work.md](docs/who-does-the-work.md#when-a-run-finishes).
- `wb status <id> --json` and `wb status --json` show `can_recheck` for each run: `true` when the last check before delivery held the run back and its finished work is kept, so `wb resume <id> --approve` checks and delivers it without building again.
- **A held-back run can be checked again and delivered from its card.** When wb says a held-back run can be checked again, Eva's card for it has the action "Check again and deliver". Approving it runs `wb resume <id> --approve --recheck --bg`: the checks run again on the finished work, without building again; if the finding is still there, the run is held back again, nothing is delivered and Eva raises a new card. `--recheck` is new in `wb resume`: it refuses, changing nothing, when the run is not held back with finished work, so pressing the card late (the run was delivered meanwhile) can never start a build. Eva records the resumed process, so the finished notice, `check_runs` and `send_file` keep following the run. With an older wb, or a run held back for another reason, the card stays as it was. See [docs/who-does-the-work.md](docs/who-does-the-work.md#when-the-last-check-holds-a-run-back).

### Fixed

- The release gates (`gates/run.sh`) now give the tests their own temporary folder and remove it at the end. Before, every run left several thousand small test folders in `/tmp`.
- **A reply that starts with an emoji or an accented letter no longer crashes the chat turn.** The filter that hides a model's thinking sliced text one byte after a character that is several bytes long, which stopped the turn with no answer (the work the turn had already started, such as a Workbench run, carried on). It now steps over whole characters, in the streaming filter and in the two places that clean a finished answer.
- **A chat turn that crashes still answers.** Before, a crash inside a turn left you with no reply at all, on the web chat and on Telegram, and on Telegram every later message got "Still on your last message". Now the turn ends with a line in the service log and a reply in the chat, sent the usual way: "Sorry, this answer failed part-way, so Eva cannot finish it. Anything it had already started, such as a job, carries on. Send your message again to try once more." The chat is free again for your next message.
- **A picture no longer stops a run as a "security issue".** The last check before delivery read every new file as text, so a rendered image, a font or an archive could be held back because a few of its bytes happen to decode to an invisible character. New files that are not text (not valid UTF-8, or holding a NUL byte) are now checked for key prefixes only. Source, scripts, markup and configuration files are always checked in full, whatever bytes they hold.
- **A run held back by the last check can be delivered without building again.** `wb resume <id> --approve` on such a run now runs the check command, the last check and delivery on the work already in the run's folder. Before, the run kept no restart point at that stage, so the same command started the whole run from the beginning. Resuming with `--reply` or `--profile` builds again as before.
- **Eva no longer loses a job when it goes on in a new process.** `wb resume` and `wb approve` continue a run in a new process, and Eva found her jobs by process id, so such a job got no finished notice, and `check_runs` and `send_file` no longer knew it. Eva now stores the run id the first time she pairs a launch with its run, and finds the run by that id from then on. A run that later gets the old process id is not taken for the job.
- When the last check holds a run back, `wb status <id>` now names each file, line and kind of finding (never the text itself), and Eva's notice says "possible secret or hidden character" instead of "possible secret".

## [0.11.1] - 2026-12-07

### Added

- **Eva tells you when a run she started has finished.** When a Workbench run that Eva launched (from a chat, the message bot, a recording or the API) completes or merges, she posts one plain message in the chat it was asked from (notice kind `task_finished`) and sends the same text on the message bot: what the job was, in which folder, how long it took, whether its checks passed ("finished, not checked" when no check ran), where to look, and the run id. It is sent once per run, also across restarts; runs you start yourself with `wb`, failed runs (which already raise a card), and launches recorded before this version stay silent. Launch records now keep the chat a run was asked from. See [docs/who-does-the-work.md](docs/who-does-the-work.md#when-a-run-finishes).
- **Eva can say what a job she started did, and send you its files on Telegram.** Two new chat tools, offered to agents that can start runs. `check_runs` answers "what happened to the job I asked for?": for the jobs Eva started in the last 7 days (newest first, at most 5) or one run id, whether each is still running, finished or failed, whether its checks ran ("finished, not checked" when none did), how long it took, its folder (by name) and run id, and for a finished job the files it added or changed in its folder, with sizes (at most 40, then "and N more"). Hidden folders, `.git`, `target`, `node_modules`, `__pycache__`, private folders (`[runs] private_folders`) and secret-looking file names are left out. `send_file` sends one existing file, as it is, to you on Telegram: from the folder of a job Eva started or from her chat workspace, never from anywhere else. It always asks first, at every safety level, with a card such as "Send lamp.glb (1.2 MB) to you on Telegram"; nothing is uploaded before you approve. Files over 45 MB, files in private folders, secret-looking names (`.env*`, `*.pem`, `*.key`, `id_rsa*` and similar) and text files that look like they hold a secret are refused; when Telegram is not set up, Eva says so and where the file is, without asking. A sent file is written to the audit log and shown on the reply (notice kind `file_sent`). Before this, Eva could not see what a finished job made and told you she could not send anything on Telegram. See [docs/who-does-the-work.md](docs/who-does-the-work.md#asking-about-a-job-and-getting-its-files).
- **Blender plugin.** The plugin catalogue has a new service, `blender` (33 services now): the MCP server Blender Lab publishes, pinned to `v1.0.3` and started with `uvx`. It makes, renders and exports 3D scenes and models, inspects `.blend` files, and searches the Blender Python and manual docs. It needs Blender 5.1 or newer and uv, and no account or key; an optional field gives the path of the Blender program. Its `_for_cli` tools start Blender in the background themselves, so they also work on a server with no screen; the other tools need a running Blender with Blender Lab's MCP add-on. Its code tools run any Python inside Blender with your rights, so every tool asks before it runs until you allow it. See [docs/plugins.md](docs/plugins.md#blender).
- `eva endpoints` now includes port `10540` in its default local-server sweep, so a local `llama-server` started with the recommended local model command is detected without passing the URL by hand.

### Changed

- `cargo run -p xtask -- dist --check` can now be run without a `<bundle>` argument; when omitted it checks the default archive for the current platform under `target/dist/` (passing an explicit `<bundle>` path still works).
- `wb` now uses ratatui 0.30 and crossterm 0.29, and `eva` uses crossterm 0.29. This removes `lru` 0.12, which has a reported soundness problem (its `IterMut` breaks Rust's borrowing rules). The `wb` screens look the same as before.
- `THIRD-PARTY-NOTICES.txt` now names only the third-party packages that are really built into `eva`, `eva-d`, `wb` and `eva-evals`. The list now comes from `cargo tree`, and the licences still come from `cargo metadata`. Before, the list came from the dependency graph in `cargo metadata`, which also holds optional dependencies that the build leaves off, so it named some packages that are never built (on macOS, four packages that only Linux builds use).

### Fixed

- On Windows, `eva doctor` now checks `PATHEXT` executable shims (`.EXE`, `.CMD`, `.BAT`, `.COM`) before extensionless files in `PATH`, so npm-installed agent CLIs (`pi`, `codex`, `opencode`) report their real versions instead of `version unknown`.
- On Windows, `eva factory new` and factory folder normalization now strip the `\\?\` verbatim canonical path prefix before saving recipes or comparing folder keys.
- `wb` now skips untracked build-artifact directories (`target/`, `__pycache__/`, `node_modules/`, `.pytest_cache/`, `.mypy_cache/`) when staging changes in repositories without a `.gitignore`, preventing compiled binaries and bytecode caches from being committed (already-tracked files inside those directories are still staged normally, and `.gitignore` is never modified).
- **A tool call cut off by the output limit no longer ends the chat turn.** When a local model ran into its output limit in the middle of a tool call, the half-written call went back to the model server, `llama-server` answered HTTP 500 ("Failed to parse tool call arguments as JSON"), and the chat fell back to the older engine, which has no tools. Now the call goes back well-formed, the model is told it was cut off and to send a shorter call, and that next call thinks less so the whole limit is there for the call.
- `thinking_headroom_tokens` on an `"openai"` lane is now added to the output limit in chat, as it already was for `"vertex"` lanes. See [docs/models-and-lanes.md](docs/models-and-lanes.md).

## [0.11.0] - 2026-12-06

First public release, at <https://github.com/jamesarslan/eva-agent-workspace>.

### Added

- **Recommended local model:** [docs/recommended-local-model.md](docs/recommended-local-model.md) recommends Qwen4-35B-A3B-Pi-Agent (Apache-2.0, a fine-tune made by Eva's author) for agent work on a computer with a 16 GB graphics card or more: which file fits which hardware, starting `llama-server` on loopback, adding it with `eva lanes add`, and making it answer first with another lane as a backup.
- **Release text from this changelog:** a version tag publishes a GitHub Release whose text is that version's section of this file, followed by install notes and how to check downloads against `SHA256SUMS`. Started by hand, the release workflow builds and checks everything without publishing a release.
- **Container image for amd64 and arm64:** each release publishes `ghcr.io/jamesarslan/eva-agent-workspace` with the tags `<version>`, `<major>.<minor>`, `latest` and `sha-<commit>`. Each architecture is built on a runner of that architecture, and the two are joined into one multi-architecture image.
- CI also builds and checks a Linux release bundle (`cargo run -p xtask --locked -- dist`, then `dist --check`), so a change that breaks the bundle shows up before a version tag.
- **Third-party licence notices:** every release bundle now has `THIRD-PARTY-NOTICES.txt`, and the container image has it under `/usr/share/doc/eva/`. It lists each third-party package built into `eva`, `eva-d`, `wb` and `eva-evals` for that platform with its licence and the licence texts. Building a bundle stops when a package has no licence or one outside the allowed list. `cargo run -p xtask --locked -- notices` writes the file on its own.
- **Safety level (Safe, Balanced, Turbo):** one computer-wide ceiling on what Eva may do without asking, kept in `<EVA_HOME>/work-level.json` with an append-only history in `work-level-history.jsonl`. A missing or broken file counts as Safe.
- `eva level` shows the level; `eva level safe|balanced|turbo` changes it at the computer. Turbo prints what it means and needs the word `turbo` typed (or `--confirm turbo` without a terminal); `--yes` is never enough.
- `eva setup` asks for the level (three choices, Safe by default) and takes `--level` for scripts. `eva setup --yes --level turbo` is refused. The plan and `eva doctor` show the level; `eva doctor` warns on Turbo.
- `GET` / `PUT /api/local/work-level` and the `work_level` health feature. Over HTTP the level can only be kept or lowered; raising answers `403` with the command to run at the computer.
- `wb run` and `wb batch` take `--safety safe|balanced|turbo` (default `balanced`, the earlier behaviour). Safe forces hands-on, keeps read-only stages read-only for every worker, uses the narrowest worker permissions, refuses workers it cannot hold, and stops on a risky command or a built-in protected path. Balanced pauses for approval at those. Turbo has no built-in risky list.
- **Phone pairing:** connect the iPhone app in one step. `eva phone` at the computer Eva runs on (also over SSH) shows a one-time code drawn in the terminal and an `eva://pair` link, lists the addresses the phone will try (same network, VPN, internet), and waits until the phone connects. `--url` adds and remembers an address (`eva phone forget <url>` drops it), `--name`, `--no-wait`, `--no-qr`, and `eva phone status`. The web interface has the same under **Settings → Phone → Show a code**. The code is 128 random bits, works once and for 10 minutes, and five wrong codes cancel it. New routes: `POST`/`GET`/`DELETE /api/local/phone/pair`, `DELETE /api/local/phone/addresses`, and the token-free `POST /api/pair/claim`, which hands the phone the sign-in token for the right code (10 failed tries per 10 minutes per address, then `429`). Health feature `phone_pairing`. A connected phone is written to the audit trail as `phone_paired`, never with the token or the code. See [docs/phone.md](docs/phone.md).
- **Projects:** folders that chats belong to. Add them with `eva project add <folder>` on the computer Eva runs on (any folder) or with **Add project** in the web interface (folders inside the home folder, with suggestions and a folder picker). A chat in a project works in that folder with Eva's own chat engine and is told the project's name and folder; the agent's permissions and approval rules do not change, and a missing folder stops the chat with a plain note. The web chat history is grouped by project with foldable groups, a **No project** group, switched-off projects folded at the bottom, a filter for long lists, and rename and move for chats. New routes: `/api/local/projects`, `GET /api/local/folders`, `PATCH /api/dots/{id}/threads/{thread_id}`; chats carry `project_id`; health feature `projects`. See [docs/projects.md](docs/projects.md).
- **Change the model order while Eva runs:** choose which model answers first, move models up or down, and leave one out for now, without editing `eva.toml` or restarting. The file stays the base; your choice is kept across restarts and counts from the next chat message, routine and note summary. `GET` / `PUT` / `DELETE /api/models/order` (also on the local socket) and the `model_order` health feature; `/api/overview` and `/api/local/lanes` follow the new order. Each change writes an audit line `model_order_changed`. Not covered: the fixed preset order of the live lookup helper.
- `eva lanes order` shows the order Eva uses now and which model answers first; `eva lanes order <name>...`, `eva lanes use <name>`, `eva lanes skip <name>`, `eva lanes unskip <name>` and `eva lanes order --reset` change it at once. `wb order` (with `use`, `skip`, `unskip` and `--reset`) does the same. Both say so in one sentence and exit with code 2 when Eva is not running.
- **Eva's first pick:** under the default run route you can choose which agent Eva uses first, instead of only `[workbench] default_profile` in the file. `PUT /api/workbench/route` accepts `default_profile` (`null` or `""` goes back to the file), refuses an unknown agent (`422 unknown_profile`) or one that is not installed (`409 profile_missing`), and writes an audit line `workbench_first_pick_changed`. `GET` adds `default_profile_source` and `can_set_default_profile`; health feature `run_route_first_pick`. The run route is also on the local socket.
- `eva route` and `wb route` show who does the work for new runs, Eva's first pick and the agents installed; `eva route default|agy-only` and `eva route --first-pick <agent>|file` change them. A command started by Eva itself can show the route but not change it. See [Who does the work](docs/who-does-the-work.md).
- `eva doctor` lists Antigravity (`agy`) among the agent command-line tools it looks for.

### Changed

- The repository is <https://github.com/jamesarslan/eva-agent-workspace> and the project page is <https://jamesarslan.github.io/eva-agent-workspace/>. `eva update --check` looks for new releases there, and `docker-compose.yml` names the published image `ghcr.io/jamesarslan/eva-agent-workspace`.
- The iPhone app is described as it is: not available yet, coming to TestFlight as a public beta. The web interface works at phone width in the meantime.
- The workflows give each job only the permissions it needs, keep no token in their checkouts, and pin every action from outside GitHub to a full commit.
- `wb` commits and merges a run's work under the name and e-mail Git has for the repository's owner, instead of its own "Workbench CLI" name. The old name is used only when Git has no name and e-mail at all, so a run still finishes on a fresh computer.
- The level is a ceiling: factory levels above it are refused (`409 above_work_level`), stored factories above it run at it and say so (`effective_level`, `level_note`), agent capability raises and `--allow` above it are refused, and the factory engine and daemon launches pass it to `wb`.
- Codex read-only stages now run with `--sandbox read-only`, and Codex build stages with `--sandbox workspace-write`.
- The factory graph route reports `protection_enforced` from a cached check of the installed `wb`.
- The quick lookup worker asks before each tool call at Safe instead of approving all tool calls.
- `GET /api/dots/{id}/threads` takes `?limit=` (default 200, at most 1000) and says `has_more`; the web interface asks for the newest 500 chats.
- The chats table gains a `project_id` column; databases from before open unchanged.
- Slack checks no longer assume fixed channel names; set them in `eva.toml` under `[connectors]` as `slack_channels = ["general", "bugs"]`. With no list, the chat look-ups and the morning brief look at the channels with recent activity that the signed-in Slack user is a member of, and at recent direct messages. Entries that are not plain channel names are ignored. **Upgrade note:** an install that relied on the channel list built into earlier versions must now list its channels in `slack_channels`.
- The morning brief asks for every connected mail account instead of "both" accounts, and the old dashboard's quick actions no longer name channels, people or a personal and a work account ("Check my unread mail", a brief "across the tools that are connected").
- The stored first pick is used everywhere the file's `default_profile` was: runs started from chat, the agent list Eva is shown, and Telegram. The `eva lanes move`, `on` and `off` help says they take effect after a restart.

### Fixed

- A model that breaks its connection just after answering no longer makes the chat request fail. On macOS the HTTP library could stop with an internal error at that moment; the call now counts as an unreachable model, so the next model in the order answers.
- On Windows, a request that carries a body and is refused for a missing or wrong sign-in token (`401`) or too many tries (`429`) no longer resets the connection ("An established connection was aborted", error 10053). The daemon now reads the unread body (up to 1 MiB, for at most 2 seconds) before it answers, so the client gets the refusal instead of a network error. The same applies to refusals from `POST /api/pair/claim`.

### Security

- The `zip` library moves from 2.6 to 9.9. Versions before 9.0.5 have published flaws in how archives are read (two entries under one name read differently by different tools, unbounded symlink targets, an authentication check skipped on a cut-off encrypted entry). Eva reads zip files when it unpacks an engine bundle, imports chat exports and checks a release bundle. An entry whose name cannot be read is now refused (engine bundles, release checks) or skipped (chat imports).

## [0.10.0] - 2026-12-04

### Added

- **Unified pure-Rust release:** Consolidated the `eva-d` daemon, `eva` CLI, `wb` workbench CLI, and 25+ supporting library crates into a single Cargo workspace (`edition = "2021"`).
- **Local-first daemon and web interface (`eva-d`, `eva-web`):** Loopback-by-default HTTP server and Unix socket support, single-owner bearer token authentication with per-client brute-force rate limiting (`429 Too Many Requests` + `Retry-After`), optional Cloudflare Zero Trust Access allowlist, live SSE turn streaming, inline approval cards, routines, notes, and run watching.
- **Adaptive Rust harness & model routing (`eva-harness`, `eva-router`, `eva-recommend`, `eva-endpoints`):** Multi-tier failover router across local OpenAI-compatible servers and cloud providers, hardware inspection (`eva doctor`, `eva hardware`, `eva engines`), model recommendations, built-in page reading, and MCP plugin support.
- **First-time setup, packs, and verifiable bundles (`eva-setup`, `eva-packs`, `xtask`):** Non-destructive `eva setup`, on-demand use-case packs, session import (`eva import`, `eva history`), SSH machine management (`eva machines`), and reproducible release archives with `SHA256SUMS`.
- **Workbench CLI (`wb`):** Isolated Git worktree task runner, memory guard, doctor checks, and deterministic secret scanner (`wb scan .`).
- **Open-source release governance:** Added MIT `LICENSE`, `SECURITY.md`, `CONTRIBUTING.md`, `CODE_OF_CONDUCT.md`, GitHub issue/PR templates, Dependabot configuration, and workspace Cargo package metadata.
