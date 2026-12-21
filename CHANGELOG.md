# Changelog

All notable changes to Eva are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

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
