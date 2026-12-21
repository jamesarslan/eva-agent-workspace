# Web interface

Eva serves one web interface. Opening `/` takes you to `/app/`. Bookmarks such as `/#/work` open the same view at `/app/#/work`. Older chat links select the requested assistant and thread when available. The old Inbox opens Chat and the connection page opens Settings. If you last used the retired dashboard, you may need to sign in once.

Open **Agents** to create a specialist and **Connections** to review sign-ins and tools. **Market** lists skills and plugins. **Library** reopens saved conversations. In Chat, **Overview** opens a second pane with the selected agent's screen, project files, terminal and a review of recorded actions. See [Agent workspaces](agent-workspaces.md) for permissions and limitations.

![Sample agent workspace in Chat](images/chat-dark.png)

Eva builds the interface into the binary from HTML, CSS and JavaScript files in `crates/eva-web`. The interface serves a strict Content Security Policy (`default-src 'none'`). The HTML, scripts and styles use `Cache-Control: no-store`. Changes to the embedded files give the scripts, their imports and styles a fresh URL, even if the version number stays the same. Reload an open tab after an upgrade to pick up the new build.

When `eva-d` is running, run `eva open` or open `http://127.0.0.1:4310/app/`. To explore the interface with neutral sample data without starting a model server, run:

```sh
cargo run -p eva-web --example preview
```

Then open `http://127.0.0.1:8787`.

## Signing in

When a sign-in token is set (`eva setup` makes one), the web interface asks for it once per browser on the page **Sign in to Eva**. The box **Access token or one-time code** takes either of two things:

- the sign-in token: run `eva setup token --copy` on the computer Eva runs on and paste it;
- a one-time code, or the whole link, from `eva connect`: the way to sign in from a browser on another computer without copying the token by hand.

Opening a link from `eva connect` shows the same page with one button, **Connect this browser**, and the choice **Use an access token instead**. The page takes the code out of the address bar as soon as it loads and sends nothing until you press the button. A link that was used or has run out gets one plain sentence saying so, and the box for a token or a new code comes back.

**Stay signed in on this browser** keeps the sign-in after the tab is closed. It starts switched on only when the address is this computer's own (`127.0.0.1` or `localhost`). **Sign out** removes the sign-in from the browser. See [Run Eva on a server](server.md).

![Sign-in page](images/signin.png)

## First steps

1. **Connect model** opens the provider picker on a fresh setup. If you have an account, choose **Manage accounts**. Add a provider, link an agent sign-in or use a local model. **Back to setup** returns you to the guide.
2. **Choose an agent** sets the starting choice. For a shared API account and approved plugins, choose OMP or Pi in Chat. Review which tools you want to share under **Browse plugins**. You can skip this step.
3. Choose **Chat** for a conversation or **Work** for a longer coding session when the agent supports it. **Choose folder** opens the picker. Select an existing folder or choose **New folder**, give it a name and choose **Create project**. You can also choose **Chat without a folder**.
4. Check the agent, account and folder before sending. A starter fills a draft. You decide when to send it.

Choose **Run offline checks** in First steps or Settings to exercise a file edit, a tool call and folder memory. Eva uses a temporary folder, reopens its test database and checks that notes stay in their own folder. The checks use no provider credits. To test your actual connection and permissions, ask Chat to read a harmless test page with a plugin you shared. The seeded web preview labels its sample results.

If you only want to explore, [try a temporary instance](setup-and-service.md) first. Use a disposable folder for that instance. A temporary Eva home still allows the tools you approve to change real files.

## Today

Choose **Today** in the sidebar or bottom bar to see requests and active sessions. **Start here** makes it the first page in this browser. Check **Proofs** to open a result or choose **Play demo** for a sample run without a worker. See [Today](today.md) for a walkthrough.

![Today in the local preview](images/today.png)

## Three spaces

- **Chat** (`#/chat`) for questions, notes and drafts.
- **Work** (`#/work`) for persistent [coding sessions](work.md) you can steer, interrupt and return to.
- **Build** (`#/factories`) for repeatable jobs, their checks and the proof ledger.

## Chat

Choose a conversation or start a new one. Pick a project, agent and model under the message. **Work** opens the current draft for review in a longer coding session. On a desktop, drag the divider beside the project list to resize it. You can also focus the divider and use the arrow keys. Double-click or press Enter to reset.

Scroll up while Eva replies to keep your place. Select **Latest** to follow the new text again.

### Eva Native in a project

With the Eva assistant, choose **Build** or **Autonomous** to let Eva propose edits and commands in the selected local project. Check the access line above the controls. **Chat** and **Plan** keep project files read-only. For a sandboxed project, open **Work**.

**Workers** adds `orchestrate` to the draft. The model can ask up to four read-only workers to investigate separate questions. They use the same model, can incur extra calls and may run one at a time. Eva collects their findings and requests approval for changes. You can also type `swarm`.

**Think deeply** adds `ultrathink` to request extra checks. Eva keeps an explicit thinking level. Selecting either shortcut again removes it before sending.

Autonomous still observes tool approvals and model limits. A retry notice explains whether the connection failed, the service is busy or the model reached its response limit. Use **Stop** to interrupt the turn.

Pending run approvals appear inline at the top with a summary and **Approve** / **Deny** buttons. When a harness chat turn asks to run a command or use an unapproved plugin tool, an inline approval card appears inside the chat (see [Safety](safety.md)). Repeatable tools (plugin calls, concrete non-shell commands such as `cargo`, file writes/edits, and sending files) also show **Allow for this chat**, which applies only to the current thread. A plugin approval is tied to the reviewed tool and connection. Changing the account requires fresh approval. For eligible files outside your project, **Allow for this session** shows the directory and file operation it covers. Other directories and sensitive files can still require review. Use the permission chip to review and reset grants. When a card asks to start a Workbench run, it also has a **Folder** and an **Agent** choice, set to what Eva picked: change either before **Approve**, and the run starts there with that agent. The server checks both and refuses a folder runs may not start in or an agent that is not installed, in plain words, without deciding anything. Under **Antigravity only** the agent cannot be changed and the card says so (see [Who does the work](who-does-the-work.md#changing-the-folder-or-the-agent-before-you-approve)). When an answer comes from a read-only backup model or another lane, a plain-language note appears under the answer explaining what happened. It follows your system appearance by default and supports light and dark themes.

For a second account, open **Models → Agent sign-ins → Add sign-in**. Pick the agent and account below a draft. If you change either in an existing chat, review who will receive its history before choosing **Share and send**. **Cancel** keeps the draft. [Set up a profile](agent-sign-ins.md) or start a new chat for a separate conversation.

Choose **Tools** in Eva Native or **Plugins** in another agent to see what the selected agent can use. For Codex and Claude, select an account here after sharing its tools in Plugins. OMP and Pi can use approved catalogue tools with compatible connections. Check the [account and project rules](plugins.md#limit-tools-for-a-conversation) before changing folders.

### Interactive questions and inline images

- **Clarifying question cards and checklists**: when Eva Native (`ask_user`), FreeHand (`eva_ask_user` via MCP), OMP (`ask`, classic or HTML form), or Claude Code (`AskUserQuestion`) asks clarifying questions, Web Chat renders an interactive card with single-choice or multi-choice options (plus optional custom text) and sends your answers to `POST /api/questions/{id}/answer`. Multi-step turns also display a live checklist updated by `update_todo` / `eva_todo_update`.
- **Inline images, lightbox, and safe downloads**: when a tool, plugin (such as Blender 3D MCP), or Workbench job creates an image or artifact under Eva's allowed folders, Eva delivers it inline in Web Chat — even when Telegram is not set up. Images are fetched through the authenticated `GET /api/files/artifact?path=...` endpoint and hydrated as `data:` URLs (strictly matching Eva's CSP `img-src 'self' data:`). Click any inline image to open a full-resolution lightbox dialog with a **Download** button; non-image artifact links trigger an authenticated download instead of navigating to an unauthenticated URL.

### Projects in Chat

Pin a chat with the star beside its name. **Pinned** shows it once at the top. Regular chats appear below, followed by **Projects**. Collapse a folder to hide its chats or use **Find a chat** to search. **Add project** opens the folder picker. **+** starts a chat in a project. **Rename or move** changes the chat title or project. The project options menu can hide or remove a project while keeping its folder and chats. See [Projects](projects.md).

A reply can show the agent and account used for that turn. A new choice in the composer applies to your next message. Older turns without a recorded destination keep their original assistant label. **Plugins** opens the selected agent's access settings. Check the account and tools there before asking the agent to use a service.

![Chat view in light mode](images/chat-light.png)

![Chat view in dark mode](images/chat-dark.png)

### Phone layout

On narrow screens and phones (shown below at 390 by 844), the left navigation rail switches to a bottom navigation bar (`Today`, `Chat`, `Work`, `Build` and `More`), and the agent and thread list moves into the top-left **Chats** button.

![Chat view at phone width (390 by 844)](images/chat-phone.png)

## Work

The **Work** view (`#/work`, health feature `work_sessions`) replaces manual tmux tabs with persistent daemon-owned interactive coding sessions across your projects:

- **Requests** lists approvals and questions above the sessions. Choose **Review** or **Answer** to open the session. A single session can have several requests.
- **Search work** finds projects, Git branches, session titles, current tasks and coding agents. Search and status filters leave pending requests visible.
- Select **Preview session** to check task progress, queued messages or whether you can resume. On a phone it opens below the row. Select the title to enter the session. Expand ended sessions within their project.
- **Project rows**: each registered project displays its Git branch and clean/dirty state, a **Host** or **Sandboxed** badge, an **Options** button (to toggle per-project OS sandboxing on Linux `bwrap` or macOS Seatbelt, off by default), and a **Start ▾** split button that launches with the project's last-used profile or opens the full session launcher (choosing harness, OMP `modelPresets` or FreeHand connection, trust mode, optional `--advisor`, and optional Git worktree).
- **Live session screen (`#/work/s/<id>`)**: streams live events over Bearer-authenticated SSE (`GET /api/local/work-sessions/{id}/events?after=seq`), survives browser reloads, collapses model thinking by default, shows one-line expandable tool calls, renders **Proof cards** (strictly amber for `unproven`, never green), offers keyboard-navigable **Question cards** (`↑/↓`, `1–9`, `Enter`, `o` for custom text) and lean **Approval cards** (with explicit confirmation on irreversible commands), and lets you **Queue** (`Enter`), **Steer** (`Alt+Enter`), or **Interrupt** (`Esc`) mid-turn while viewing live Tasks, Queue, Proofs, and Session info in the side pane.

![Work shows two pending requests and a running task beside the project list](images/work.png)

In **Essentials**, choose **Plugins** or **Models** directly in the sidebar. With **All tools** or **Everything**, expand **System tools** for Packs, Plugins, Models, Machines and This computer. A direct link opens the group for you. At the Essentials level, Models stays visible on its own.

## Watch factory

Open **Watch factory** from Work, Runs or Plugins, or type `/watch-factory` in Chat. **Sessions** follows agents in a project. **Automation** shows a staged run or a factory plan on this computer.

### Try the example

Select **Play example** to see a date filter bug move from planning to review. The replay opens on a question from the reviewer while the tester keeps working. Select **Play from start**, drag the timeline or select a team message to see what the agents knew at that point. All messages and times in this example are scripted. Playback runs in your browser without starting a job, calling a model or changing a project.

Switch between **Map** for the dependencies and **Studio** for illustrated workstations. Select a step to see its owner, status, timing and related steps when available. Use the arrow keys to move in the direction shown on screen. Home and End go to the first and last steps. Enter opens the focused step. **Pause animation** stops movement in Studio. Studio follows your device’s reduced motion setting. The separate **Try steering an example session** link opens the practice sessions from Today.

### Follow an automation

Choose a staged run or factory plan in **Automation**. A run shows the stages and elapsed times reported by Workbench. The arrows show stage order. **Open run** takes you to the full record. A factory plan shows how the recipe connects its steps. Active commands and the latest result appear separately because they cannot establish which steps ran.

In **Sessions**, select a staged run and choose **Stage map** to follow it directly. In **Build → Factories**, open a local factory’s Watch tab and choose **Factory map** to inspect its plan. Once the map loads, you can bookmark the address. If the run or plan becomes unavailable, Watch asks you to choose another.

### Follow a project

To follow a specific agent, select its Work session in **Sessions** or choose **Live stats** in its Work preview. Reloading the page or switching to **Automation** and back to **Sessions** keeps that project and Work session selected. A missing or filtered session stays unavailable until you choose another or clear the filters. **Open in Work** takes you back to the selected conversation.

In **Sessions**, choose a project. A single Work session opens directly. For several sessions, the overview shows the number in each state. Select **Needs you** to see outstanding requests, or **All** to remove the state filter. You can filter by source, folder, task or agent. **New task** opens the Work launcher with your brief ready to review. Expand **Folder & tools** to see the full path and project shortcuts.

When Work reports helper activity or exchanges, **Agent map** shows up to 12 recent steps and 20 exchanges from the latest turn in view. A helper’s time spans its start and latest report. Select a message to jump to a linked reply, or select a reply to return to its original message. Arrows require matching tool or reply identifiers. **No linked reply in recent events** means Watch has no matching reply in this part of the conversation. The sender may still be working.

Select **Follow current** to return to live activity after inspecting a step. An outstanding question or approval belongs to the session. Choose **Review in Work** to respond.

In **Build → Factories**, **Watch** on a local factory opens the saved project with that exact folder. If Eva cannot identify a single project, add or restore the folder in Work. A matching name on another computer cannot select a local project. Choose the **Watch** tab directly to browse other local projects.

Work sessions started from a folder appear under the nearest registered project. If an active agent reports a task list, its row shows the completed count and current task. You can search for the current task by name. When the turn ends, the count disappears.

Select **CPU**, **Memory** or **GPU** to sort by the highest reading. Select the same heading again to restore the usual order. When Work sessions share a title, Watch adds the measured process ID beside each matching title. Search for a number or enter `PID 123` to find that process.

Select a session to see its process ID and count. Expand **How readings work** for the sample time, chart interval and the share used by child processes when available. The totals already include that share. Watch keeps up to 20 readings in this tab. The chart starts over when Work starts a new process, even if the operating system reuses its ID. A dash or **No data** means a reading was unavailable. A measured zero appears as zero.

**Session age** uses the clock on the computer running Eva and includes idle time since Work created the session. For an ended session, **Session span** stops at the recorded end time. For OMP, the token count and cost estimate cover only the latest model step in the recent activity. OMP can return zero when the model sends no accounting data. In that case Watch shows **Cost unavailable**. Check your provider for the billed total.

On macOS and Linux, Watch can measure a local agent started by Work or found in the selected project. It includes local child processes owned by the same user. A nested agent listed separately gets its own readings. CPU comes from `ps` and can exceed 100% across cores. On Linux it is an average over each process’s lifetime. Memory sums resident sizes, so shared pages may count more than once. On supported Linux systems, GPU shows the highest compute utilization that `nvidia-smi pmon` reported for one process on one device. Shared model servers, remote inference, saved sessions and runs without a verified process have no separate readings.

On Windows, **Direct process only** means Watch measures the program Eva started for that Work session. A launcher can start a heavier child whose usage is excluded. CPU is the average across all cores used by the process since attachment or the previous reading. One fully occupied core counts as 100%. Memory is its current working set. Watch uses the original process handle and checks the start time. When the process ends or the counters are unavailable, readings disappear. Outside discovery and GPU readings are unavailable on Windows.

- **Work** streams a session. Queue a follow-up, steer the current turn or interrupt it. Open Work to answer questions and review approvals. When OMP supplies displayable advisor notes or peer messages, Eva includes them in local session history. **Replay exchange** shows the recorded sender, recipient and message. It never grants approval.
- **Staged runs** show the current step and the stages reported by the run. Open a run for its evidence.
- **Outside Eva** finds recognized agent processes on the same Mac or Linux host, inside the selected project. A separately registered subproject has its own scope. Discovery requires sign-in and an enabled terminal. Interpreter wrappers, containers and custom tmux sockets can prevent detection.
- **Saved sessions** shows recent history for that folder. Select a session to read its turns. Review the resume command in Terminal after checking that the original agent has stopped.

For agents you start yourself, use a dedicated pane such as `tmux new-session -s sample-work omp` in the project folder. On a verified dedicated pane, **Send** types the prompt and presses Enter. Check the visible screen first, especially if someone else is using the pane. **Interrupt** asks for confirmation. A shell-launched agent may allow preview only. **Review tmux attach** prepares an editable Terminal command that shares the session when you send it. A process without a verified pane shows metadata only.

Terminal output may contain private information. Eva reads it only when you select a verified agent. Process readings require sign-in and an enabled terminal. In **Settings**, use **Live monitor** to hide the overview or disable outside discovery in this browser. You can still see readings for agents started by Work when outside discovery is off.

![Watch shows six sample tasks, their stages and a question from the builder to the tester](images/watch-factory.png)

## Runs

The Runs view lists background Workbench runs grouped by All, Active, Needs attention, and Finished. When remote computers are paired over SSH, a **machine switcher** lets you view runs on this computer, a specific paired machine, or all machines together, with a machine badge on remote runs. Selecting a run shows its stage timeline, live progress steps, and why a run is waiting for approval or held back.

**Cost and tokens** in a run's Details can be estimates. If a worker omits a price or a token count, Workbench can save zero. Eva shows **Unavailable** for those values and keeps any known input or output count visible. A run estimate already includes the priced steps. Avoid adding stage amounts again. A zero in the raw log can mean a missing price. Check your provider for actual charges and what your subscription covers. Factory limits set timeouts and restrict run counts. They do not cap spending.

![Runs view](images/runs.png)

### Starting a run

**New run**, at the top of the Runs view, opens a form. It is shown when the daemon lists `run_start`.

- **Folder on the server**: your main project (`default_repo`), the scratch folder, each folder listed under `[workbench] run_folders` in `eva.toml`, and the folder of each [project](projects.md) that is switched on (marked "project"). **Folder inside it** takes a path below the chosen folder, such as `services/api`. Eva starts runs only in these folders; for any other folder the server refuses and names the setting to change (see [Who does the work](who-does-the-work.md#which-folder-a-run-works-in)).
- **Task**: one task, in your own words.
- **What should the agent do?** With **Look into it and ask me first** (chosen for you) the agent looks into the task, writes a plan and waits for your answer before it changes anything. With **Make the change** the agent plans and makes the change without stopping to ask; your project's checks still run.
- **Agent**: the agents installed on the server that the run route allows, with Eva's first pick chosen for you. Under **Antigravity only** that is the only one.

**Start run** hands the task to the Workbench. The run is started as the assistant Eva: the server checks that Eva may start runs, the same check a run asked for in chat gets, and writes the start to the audit log. The new run appears in the list a moment later. When the server refuses, the form shows the server's own sentence and keeps what you typed. Fresh data in the background does not redraw the form while you are using it.

### Replying to a run

A **Queued** run is waiting to start. A **Paused** run may need attention on the computer running Eva. Neither state asks for a reply. **Watch factory** uses a clock for queued runs, two bars for paused runs and a question mark for requests.

Open an input request or plan review in **Runs**. Read **Plan and questions** when available. **Your reply** appears for supported local requests when the host advertises `run_reply`.

- **Reply** sends feedback. In a plan review, this asks for a revision. Other workflows may continue making changes.
- **Reply and do it** asks once more before requesting the changes.

If the plan changes while you are reading, Eva keeps your draft and cancels any open confirmation. Review the updated request before sending. Answer remote runs on their own computer.

If you see **Check before resending**, select **Check run**. Eva reads the latest activity and keeps your draft. It never repeats the reply for you. If another person already answered or the worker started, watch the run. Only reply again after checking the current request.

For a safety finding, open the matching approval or check `wb inbox` on the host. Review the finding and use its dedicated approval or rejection action.

## Factories

In **Build** (`#/factories`), open **Setup** to inspect a factory’s folder, worker and checks. Choose **Tasks and runs** to check existing runs or enter a task. Leave **Preview command only (dry run)** checked to see the command before running it.

Use **Refresh** to check the latest recorded tasks. If someone already started the same task, Eva shows their run ID and keeps your draft. Other tasks can still start. A record can outlive an interrupted worker. Check the worker and its output before retrying. If the recipe changed, review the new setup and preview the command again. Eva never retries a launch on its own.

**Last recorded result** shows the last command to finish for this factory, even if the setup has since changed. Its ID belongs to the factory ledger. **Setup checks proven** describes the original checks. Review the worker output and any required proof before accepting the work.

- **Guided wizard & Server Folder Picker**: walks through picking a folder via **Browse folders…** (showing registered project chips and live home-folder browsing on the server), read-only inspection of languages, Git status, rules files, and proposed checks, configuring **Proof checking** (require proof artifacts, loopback browser URLs, protected path globs, fresh-context verifier), and choosing a worker/autonomy level (`Guarded` by default).
- **Proof ledger** lists proof bundles for each candidate commit (`GET /api/local/proofs`, health feature `proofs`). Filter by **Failed**, **Unproven** or **Verified**. Expand a record to inspect command checks, artifacts and the verifier’s verdict.
- **SVG pipeline view**: shows each factory's stages as an interactive node graph so you can inspect inputs, checks, and delivery mode (such as its own branch).
- **Import existing folder**: an inline drawer with **Browse folders…** auto-detects existing project folders and pre-fills rules files and test commands.
- **Multi-machine switcher**: when SSH machines are paired, switch between this computer, a named remote machine, or **All machines**, with remote factories clearly marked by a machine badge.

![Build lists factories and proof results for three sample commits](images/factories.png)

## Templates

Open **Settings → General → Templates** to [save a prompt](templates.md#save-a-prompt-in-eva), edit a personal template or duplicate a starter. Use **Personal** to show your own templates. Direct links such as `#/templates/bug-to-regression` still work.

In Chat, Work, New Run or a local factory task, select **Insert a template** or type `/template` and press Enter. Search by name and preview the filled prompt. **Append to draft** keeps the original text. Editing an answer clears the preview. The picker leaves the project, agent and permissions alone.

From the gallery, **Review in Runs** opens a new run form for a supported job. Check the folder, worker and prompt before launching. Try the [worked recipes](recipes.md).

![Template gallery in the sample preview](images/templates.png)

A fresh installation has 30 built-in templates. The preview has five extra examples for older demo links. [Try the starter tasks](templates.md#a-first-run-in-english-or-swedish).

## Coding Sessions

The Coding Sessions view (`#/sessions`) lists active and recent coding sessions across supported worker tools for a chosen folder:

- **Session list & status**: shows each session's title, worker tool, turn count, and whether it is **Active** or **Ended**.
- **Inspect, resume, and end**: selecting a session opens its recent turns, provides a copyable terminal resume command, and lets you end an active session cleanly.

## Routines

The Routines view manages scheduled read-only tasks Eva runs for you (see [Routines](routines.md)).

- **Empty state**: before you add a routine, the page shows `No routines yet.`, a **New routine** button, and the inline sentence box (`What should Eva do, and when?`) with two clickable example prompts and **Continue**. Once you have routines, click **New routine** at the top to open the same prompt box.
- **Review and edit**: clicking **Continue** opens **Check routine details** with an `Understood:` line and fields for **Name**, **Request**, **Agent**, **Schedule** (`By hand`, `Every day at`, `Weekdays at`, or `Every N hours`), and any added **Plugin accounts** (each noting that only tools allowed to run without asking are used). If Eva could not tell the schedule, it picks **By hand** and shows a note so you can change it before clicking **Save**. Editing an existing routine opens the same form titled **Edit routine**.
- **Routine rows**: each row shows the routine name, schedule, next run (when enabled and scheduled), and last outcome (`Done`, `Failed`, `Skipped because the last run was still going`, `Missed while Eva was off`, `Interrupted by a restart`, `Stopped`, `Running…`, or `Never run`). Every row has an on/off switch and a **Run now** button that switches to **Stop** while the routine is running.
- **Expanded details and recent runs**: clicking a row shows the saved request, agent and plugins, **Edit** and **Delete** controls (Delete asks inline `Delete this routine?` before removing it), and up to 20 **Recent runs**. Each run shows its outcome, start time and duration, summary, tools used, any refused steps under **Not done because nobody was there to approve** (if a finished run only had refused steps and used no tools, its status dot stays neutral), and a **Read the whole answer** button that opens the routine's chat thread.

If your browser is in a different timezone from `eva-d`, a note at the top explains that schedules run in Eva's local time while next-run times are shown in your browser's time. Against an older daemon without custom routines, the view shows `Routines need a newer Eva on this computer`.

## This computer

The This computer view summarizes local CPU, memory, and GPU hardware along with health checks and any running model servers on loopback. Use **Check again** to refresh the status without leaving the browser.

![This computer view](images/computer.png)

## Models

Search **Models** for a provider, model ID or OMP preset. Choose **Use in Chat** for the current draft. To reuse that choice, select **Set for new OMP projects**.

Choose **Add provider** for a [sign-in](agent-sign-ins.md), OpenRouter or another compatible API. See [Model connections](model-connections.md) for shared accounts and **Transfer setup**.

Set a default for each agent in **Agents & defaults**. Use **[Local models](local-models.md)** to connect a port, download a model or run the built-in server.

![Models view](images/models.png)

## Machines

The Machines view lists other computers attached to Eva over SSH, their last reachability check, and whether OpenSSH negotiated a hybrid post-quantum key exchange. Each card provides a **Check now** button and a copyable `eva machines pair` command, with a copyable `eva machines add` command below to attach another machine.

![Machines view](images/machines.png)

## Web Terminal

The Web Terminal view (`#/terminal`, visible at **Work** and **Build**) provides an interactive terminal session running on the computer `eva-d` runs on, backed by the pure-Rust PTY crate `eva-terminal` (`terminal` health feature).

- **Quick-command presets**: launch a plain interactive shell (`shell`) or one-click vendor sign-ins and diagnostics without typing commands by hand:
  - `freehand-login-vertex` (`freehand login vertex --default`)
  - `freehand-login-chatgpt` (`freehand login --no-browser`)
  - `freehand-login-anthropic` (`freehand login anthropic`)
  - `freehand-login-openai` (`freehand login openai`)
  - `freehand-login-copilot` (`freehand login copilot`)
  - `freehand-status` (`freehand status`) and `freehand-doctor` (`freehand doctor`)
  - `eva-plugins-list` (`eva plugins list`) and `eva-doctor` (`eva doctor`)
- **Security and limits**: REST endpoints require your bearer token (and Cloudflare Access when configured); attaching a WebSocket (`/ws/terminal/{id}`) checks `Origin` against `Host` and consumes a single-use ticket (15-second TTL by default) on the first frame. Defaults allow at most 4 concurrent sessions and close idle sessions after 30 minutes, with environment sanitization, optional working-directory root restrictions (`[terminal]` in `eva.toml`), and audit log entries for every session lifecycle event.

## Plugins

The Plugins view displays available service plugins grouped by purpose (such as Code, Communication, and Planning) alongside a **Starter kits** tab, **Makers**, **Custom MCP servers**, and a search box. Each plugin row shows whether it is added, still needs a key in your credential vault, or has not been added yet, and opens when clicked to show details and setup steps.

- **Inline account and tool management**: when the daemon advertises `plugin_crud`, you can add a new plugin account, edit fields or secrets, remove an account, click **Test** to verify credentials and local launcher readiness, and inspect or toggle which tools on that account may run without asking — all from the browser.
- **Makers (Skill Maker & MCP Maker)**: guarded generators that stage a reusable skill folder or a local MCP server. New items stay disabled until reviewed, run a secret scan before staging, and require explicit approval before running a sandbox test.
- **Custom MCP servers**: register and manage your own `stdio` or Streamable HTTP MCP servers. Servers are disabled by default, can be toggled or removed, and support an explicit **Test in sandbox** action that probes available tools in a scrubbed environment.

![Plugins view](images/plugins.png)

## Folder memory

See [Memory and long chats](memory.md) for what Eva keeps between turns, when a summary is used and how to review or clear a note.

In **Settings → Memory**, choose **Add folder** and select the computer and folder. Turn on **Use notes for this folder**. Save a short note such as “Use the green finish.” In a new chat for that project, ask “Which finish should I use?” Try the same question in a sibling project to check the boundary. An enabled **All projects** note is shared by design. For a paired computer, choose **Check remote memory** to review and change the settings of that [registered project](memory.md#use-folder-memory-on-a-paired-computer). Choose **Keep notes here** for a local reference instead. The two locations keep separate notes.

**Save marked decisions** is a separate opt-in. Start the first line of your own message with `Decision:`, `Constraint:`, `Procedure:` or `Lesson:`. Keep the note to 400 characters or fewer. Eva skips duplicates and suspected secrets, and limits automatically saved notes to 100 per location. It makes no extra model call for this. You can opt into empty folder memory for new projects separately. Existing folder preferences stay in place.

Notes stay in the local database. For each Chat question and the first regular Work message, Eva searches saved notes locally. A short prompt of up to 1,200 characters can go to the model. Eva alternates between the enabled folder and **All projects**, putting matches for the current request first in each location. A note with more negative than positive ratings stays out of that prompt.

Switching off a location stops future lookups there. Already shared conversations keep their earlier contents.

Manual compaction summarizes recent messages from one agent’s default conversation. Only that conversation uses its summaries automatically. Named chats and projects keep their own history. Explicit archive search can still find the summaries, and imported reference material remains shared.

## Settings

Choose **Settings guide** in Settings or First steps. In Chat, try `/settings Show fewer tools` or `/inställningar Visa färre verktyg`. The [guide](guide.md) shows a change before you decide. It runs in the browser without a model.

Under **Settings → General → Appearance**, choose **System**, **Light** or **Dark**. Pick **Classic** for the original teal accents, **Ocean** for blues or **Paper** for warm earth tones. This browser remembers your palette when you switch between light and dark or follow your device.

Settings also shows the server address and sign-in state. You can change the order Eva tries her models in and choose who does the work for new runs.

- **Messaging** lets you pair a private text chat with [Telegram or WhatsApp Business](messaging.md). Try **Practice commands** to switch assistants, projects and chats without connecting an account.
- **Quick Jump (`Ctrl+K` / `Cmd+K`)**: jump directly to any view or settings section from the keyboard without hunting through menus.
- Use **Find a shortcut** to search the visible settings by name or description. Escape clears a search.
- **How much to show** controls which tools appear. **Essentials** keeps the three spaces, Today and the most common tools. **All tools** adds runs, machines, routines and other controls. **Everything** also shows raw paths and folder details. Your selection has no effect on the computer’s safety level.
- **Chat harness, FreeHand connections, and connected agents**: choose the default chat agent (`Eva Native`, `FreeHand`, `OMP`, `Claude Code`, `Codex CLI`, `Antigravity`, or `classic`) and default chat mode (`Chat`, `Freeform`, `Plan`, `Build`). Under **FreeHand connections**, switch atomically between configured connections (such as **Google Vertex AI** and **OpenAI / ChatGPT**) without editing config files — stale provider fields are cleared automatically so Vertex settings never bleed into ChatGPT. When using ChatGPT on a remote server where `~/.freehand/auth.json` is absent, Settings offers a **Remote ChatGPT sign-in** helper to open the Web Terminal preset and paste the `http://127.0.0.1:<port>/auth/callback?...` URL back to `POST /api/local/freehand/callback-relay` without exposing tokens. Below it, **Connected agents** lists every detected agent (including run-only **Pi**) with installed/ready chips and sign-in links.
- **Models Eva uses, in order** (All tools and Everything): every model Eva can answer with, in the order she tries them, with the one that **Answers first** at the top and whether each is ready. When the server lists `model_order`, each model has **Use first**, **Move up**, **Move down**, **Leave out** and **Bring back**; a change applies from the next message without a restart, and a reply that is already being written keeps the models it started with. After a change the panel says it came from an app and offers **Back to the order in the file**. A model switched off in Eva's settings file cannot be used first from here; its row shows the `eva lanes on <id>` command to run at the computer, followed by a restart. Eva refuses to leave every model out. Older servers show the same list read-only, with a line saying the order is changed with `eva lanes move` at the computer and a restart.
- **Who does the work for new runs** (All tools and Everything): **Eva chooses** or **Antigravity only**, then the agents installed on the server (with the Antigravity version when it is installed). When the server lists `run_route_first_pick`, you can choose **Eva's first pick** among the installed agents, and go back to the settings file's pick with **Use the settings file's first pick**. Under **Antigravity only** the first pick is kept but not used. When the server refuses a change, the panel shows the server's own sentence under **Not changed**.
- **Phone**: right after the connection panel. **Show a code** makes a one-time code for the iPhone app and shows it with the addresses the phone will try, a countdown, notes on reaching this computer, **Cancel**, and the last phone that connected (or the last browser, when a browser connected last with a code from `eva connect`). Shown when the daemon lists `phone_pairing`. See [Connect the iPhone app](phone.md).
- **Maintenance & Updates**: surfaces local version and platform details, install mode (`bundle`, `cargo`, or `source`), data and `eva.toml` paths, and rollback/update hints (`eva update --check`, with `*.previous` binary backups kept by `install.sh` / `install.ps1`).

![Settings view](images/settings.png)
