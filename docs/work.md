# Work sessions

A Work session runs on the computer hosting Eva. Eva starts the tool (Oh-My-Pi by default), records the session and shows the requests the tool sends for approval. You can close the browser, open it again on your phone or reattach from a terminal while the session keeps going.

## Chat, Work and Build

Eva has three spaces. They do different jobs.

- **Chat** is everyday conversation, one answer at a time. A chat works in the agent's own folder inside Eva's data folder, unless you put the chat in a [project](projects.md).
- **Work** (`#/work`, `eva work`) is a coding tool that keeps running in a project folder. You talk to it, it reads and changes files and runs commands, and it asks you when it needs you. One project can have several sessions.
- **Build** (`#/factories`) runs repeatable factory runs: a task goes through fixed steps, and checks prove the result before anything is kept.

When you bring a draft from Chat, Work keeps the project fixed. Switching between Eva Native and OMP keeps the same shared account. Eva Native shows it as a model preset and OMP shows it under **Account**. If the agent cannot use it, choose a compatible agent or another account.

Check the model and access before starting. **Back to Chat**, Escape and the close button return to your original draft and discard edits made in Work.

Work starts the review at **Ask for everything**. If your server lacks that option, choose access explicitly. Chat history, tool selections and approvals stay in Chat. Check the agent’s own limits below before starting.

## Assign work from Chat

Use `/team` in Chat or **Plan Work** for one to four reviewed jobs. Match each to a local project, a role and an available model. `/remote` opens the separate SSH session review. See [agent workspaces](agent-workspaces.md#start-a-team-from-chat) for handoffs, the planner MCP server and remote OMP.

## Check progress

Press **G W** to open Work. **Working** means the agent is busy. **Ready** means it is waiting for input. **Needs model** means Eva Native has no configured route for the session. A project can have several live sessions, even when none is working.

![A project list with requests, a running test and its task preview](images/work.png)

Select **Preview session** at the right of a row. A wide window shows a preview beside the projects. A phone opens it under the row. Select it again to close it. When an agent reports tasks, the preview shows how many are complete and the current task. **Open to resume** takes you to the conversation. The agent waits for you to resume or send a message.

Use **Requests** to open the original question or approval. Filtering by status or typing into **Search work** keeps those requests visible. Expand a project's ended sessions to read past work. The list shows up to 50 sessions with live work first. When older sessions are outside this list, search and counts cover only the displayed set. When all sessions have ended, the latest session in each project is visible. Expand the earlier sessions or choose **Ended** to see them all.

Select **Live stats** in a live session’s preview to see its CPU, memory and any available GPU readings in [Watch factory](web.md#watch-factory). **Open in Work** returns to the selected session.

Inside a session, check the project, agent and access under the title. On a small screen, open **Details** for the folder, tasks and session settings. Press Escape or choose **Close** to return.

While this page is visible, Eva checks session activity every ten seconds. Use **Refresh** to check branches, local changes and project settings again. **Watch factory** also shows supported sessions that started outside Eva.

## Starting a session

You need a [project](projects.md) first: the folder the tool works in.

- In **Work**, choose **Start** to review the agent, model, account and task. **Quick start** reuses the project’s last settings when available. Open **Access** to check permissions and **Session options** for Advisor or a separate Git worktree.
- To try a new preset or account, clear **Remember settings for Quick start** or use `eva work start PROJECT --preset NAME --once`. Your access level stays as selected. Drafts brought over from Chat start with this box clear.
- With OMP’s own sign-in, choose a **Preset**, then change **Main model** or **Thinking effort** for just this session. **Reset** restores the preset. The other roles stay in place.
- Open **Project options** beside **Start** to change the sandbox or [folder memory](memory.md). **Memory on** appears under the project name when enabled. Turning it off keeps notes already saved.
- If you see **Choose model** or **Choose agent**, open the form and select an available option. **Connect a model** takes you to Models. Choose **Back to Work** in the same tab to recover the folder and unsent draft, then review the model before starting. Refreshing or signing out can discard a draft. An installed agent may still need its own sign-in.
- From the terminal, you can start a session, override a preset’s main model or attach to a new worktree.

  ```sh
  eva work start web-app "Fix the failing date test" --preset fast
  eva work start web-app --harness omp --preset fast --connection default --model openrouter/vendor/model --effort high
  eva work start web-app --trust ask --worktree --attach
  ```

  The project comes first (its name or its `p_…` id), then the first message. Options you leave out come from the project's last session. Other options: `--harness omp|freehand|claude|codex|eva`, `--trust strict|ask|experienced_engineer`, `--advisor` (a second model reviews the work), `--worktree` (work in a separate Git work copy, kept in Eva's data folder) and `--attach` (follow the session in this terminal straight away).

`eva work` on its own shows what needs you, your projects and the open sessions.

![Work session setup with the project and task beside the preset, model, thinking level and access controls](images/work-start.png)

### Presets

To keep your coding agent and choose an API account for this session, see
[Use a named account](model-connections.md). Choose **Agent default** to use
the agent's own configuration.

Choose **Start** to change a project’s last choice. **Agent** controls which models appear.

- **Eva Native** lists ready model connections from Eva's settings, including OpenRouter Free when configured. The web launcher prefers the active native model for a new project when Eva Native is the Chat engine.
  - **Project tools** keeps conversation history with a compatible direct model. It can read the selected project, request edits and run commands. Check **Access** before starting. This mode is unavailable inside an OS sandbox, with the advisor or when following an order of fallback providers. For a terminal launch use `eva work start demo-repo --project-tools --preset lane:example --trust smart --once "Check the tests"` with an actual lane ID. At Safe use `--trust strict`.
  - **Messages only** sends just the current message to a specific provider. It has no project tools or conversation history. If the connection fails, Eva reports the problem without trying another provider. Older sessions keep their original mode.
  - **Follow Eva’s model order** lets Eva try the next connection if one fails. A command-line tool can be first or a fallback. It runs with its configured arguments and access. Work trust modes do not restrict what that tool can do on its own. Check the order in Settings before you start.
- **OMP** lists models and saved presets. Search by model ID or choose a source to see just its models. `eva preset list` shows OMP presets, FreeHand connections and sandbox availability.
- **FreeHand** can use a saved API account with FreeHand 0.1.5 and ACP on macOS, Linux or WSL. This requires Turbo, Experienced engineer, the default preset and Advisor off. FreeHand can run commands without asking. Eva checks the version and private profile before sending a prompt, including on Resume. If either check fails, the session stops without switching accounts. **Agent default** uses FreeHand’s own configuration.
  - FreeHand’s ACP interface cannot select a host connection by name. To use one of the connections listed by `eva preset list`, make it active in FreeHand first. In Work, choose **FreeHand default** and **Agent default**. If an older project names a host preset, review the account and choose the default preset before starting a new session.

Set the default for new projects under **Models → Agents & defaults**. An OMP model or preset takes precedence over a saved API account. Existing projects keep their own settings.

Imported presets keep their original model IDs. If OMP does not list the exact provider and primary model on this computer, Eva marks the preset unavailable. Connect the provider in OMP or choose another model. Work checks the model OMP reports before sending a prompt. OMP resolves auxiliary roles separately.

### Change models during a session

When OMP is idle and using its own sign-in, choose **Switch model** beside the prompt.
Search by model ID or preset name to find the preset's main model.
Review the provider before switching. Your next message can share the conversation
with that provider. Eva restores the choice on resume and leaves other preset roles
and project defaults alone. Per-session tool approvals reset on a switch.

In an attached terminal, use `/models openrouter` to search and `/model provider/model`
to switch. From another terminal, use `eva session model ID --find openrouter` and
`eva session model ID provider/model`. Use the full ID from the list. To adjust
thinking on the current model, choose a supported level beside the prompt,
type `/effort high` while attached or run `eva session model ID --effort high`.
Eva checks the model and level with OMP before accepting the change.

Choose **New session** to change the agent, full preset or pinned account in the same project.
Only your unsent draft carries over. Review it before starting.

For project files and plugins in **Chat**, open the project and select **Eva Native**.
For ongoing coding work with selected plugin tools, use OMP as described below.

### Choose plugin tools for OMP Work

Each OMP Work session starts with Eva plugins off. For example, to ask what is in
a Blender scene, share just `get_scene_info` and review the first request.

1. In [Plugins](plugins.md#using-selected-tools-in-omp-work), open the account.
   Use **Projects** to connect your saved project and turn on **OMP project**.
   In **Choose Chat tools**, select each tool in the **OMP** column and save.
   This also lets eligible OMP chats use those tools without a Work approval.
2. In **Work**, choose **Start** for that project. Select **OMP**. With
   **Agent default**, pick a ready preset or an exact main model. For a
   [shared API or local model account](model-connections.md), keep the **Default**
   preset. Leave Advisor and the separate worktree off.
3. Open **Choose plugin tools** and check the tools you want for this session.
   The limit is 24 tools across four accounts. Start the session. The selected
   model receives tool descriptions and the text returned by approved calls.
   Choose tools whose results you can share with that model.
4. Review the account, action and arguments in **Needs you**. **Approve** allows
   one call. When offered, **Approve for this session** covers routine reads by
   that same tool on that account. Sensitive calls and changes still ask each time.

Choose **Save for folder** to keep a list. Next time choose **Use saved list**
or start from the terminal. Use your own project, preset or account ID.

```sh
eva work start demo-repo --connection default --preset review --saved-tools
eva work start demo-repo --connection ID --saved-tools
```

The first command uses OMP’s sign-in. The second uses a shared account from
`eva work connections`. Both check the saved list and pin the primary model for
this session. With OMP’s own sign-in, built-in tools are limited to read, write
and edit. To switch models with tools attached, start a new session.

Under **About this session**, **Plugin tools at launch** shows which tools OMP
registered when the session started. Older sessions may show OMP’s tool names
without account labels. The list records the original selection, even after
you change permissions or resume the session.

Eva checks permissions on every call. Revoking access or replacing the model
credential while a request waits prevents that approval from running the tool.
Stopping a turn cannot undo an action that has already run. Resuming restores
the conversation without plugin access. To use tools again, select them when
starting a new session.

**If tools are missing**, check the project's access, the Eva agent's plugin
permissions and your model account. Agent default, saved agent sign-ins, Plan
mode and sandboxed projects do not support these tools. Safe mode, read-only
accounts and read-only or draft agents require the server to mark each tool
read-only. A destructive label disqualifies it. Eva checks this at launch.
Use an OMP version that supports host tools and keep the Eva CLI beside
the daemon.

## Trust modes

### Hands-free edits and tests for one session

1. Open a saved local project in **Work** and choose **OMP**.
2. Select **Use once**, check the folder and model, then choose **Start session**.
   **Undo** restores your previous access choice before you start.

OMP can make routine edits and run tests without interrupting you. Eva still
reviews each tool request. Pushes, installs, access to secrets and actions
outside the project can still pause for your approval. The choice needs
**Balanced** or higher on the host. It leaves the computer’s safety level,
your project’s saved settings and plugin permissions unchanged.

**Stop turn** interrupts the current step. The session keeps its access when
you send another message or resume it. Choose **End session** to close it for
good. Start a new session to use the project’s saved access again.

Commands can reach other files on the same computer. Enable the project
sandbox for operating system limits. **Turbo** gives coding workers wider
access across the computer. You can leave it off for this workflow.

### What each mode allows

For requests a tool sends to Eva, the trust mode decides which Eva answers for you and which wait for you.

| Trust mode | Runs without asking | Asks you |
|---|---|---|
| **Strict** | Reading and searching files. | Every file change and every command. |
| **Ask** | Reading and searching files, and simple check commands such as `cargo test`, `npm test`, `pytest` and `git status` (one command, nothing chained or redirected). | File changes and every other command. |
| **Experienced engineer** | Normal work inside the project: reading, editing files and running commands. | Steps that cannot be taken back: force-pushing, deleting with `rm -rf` outside the project folder, deploying, `kubectl delete`, `DROP TABLE`, `DROP DATABASE` and `TRUNCATE TABLE`, publishing a package, merging a pull request, sending email or messages, and sending data to another computer with `curl`. |
| **Turbo** | All requests handled by Eva's Work trust policy, including destructive commands and actions outside the project. | The agent can still enforce its own checks. |

`eva work start PROJECT --yolo` is equivalent to `--trust turbo`. Add `--once` to use Turbo for
just this session. Otherwise a successful launch saves Turbo for the project. Choose
`--trust ask` or `--trust strict` to change it back.

### Trust modes and the safety level

The computer's [safety level](safety.md#the-safety-level) (`eva level`) caps the trust mode:

- **Safe:** only Strict. New sessions start in Strict.
- **Balanced:** Strict, Ask or Experienced engineer. New sessions start in Experienced engineer.
- **Turbo** also permits explicit Turbo trust. New projects start in Experienced engineer.

A project's last choice wins over the starting mode; when the level no longer allows it, the session starts in the highest mode the level allows. Eva reads the level again for every request, so if you lower it while a session runs, the session drops to what the new level allows.

The computer must already allow Turbo for a Turbo launch. Eva keeps the agent's own permission settings in place.

Trials start at Safe and keep their settings separate. If the launcher offers **Trial safety**, choose **Balanced** there and reopen the Work launcher. Review which trust mode is selected before you start. Changing the level of your installed Eva leaves a running trial unchanged.

## Approvals and questions

When the tool wants to do something its trust mode does not cover, the session shows **Needs you**.

For example, if OMP asks to read `notes/brief.md` outside your project, choose **Allow for this session**. A later prompt in the same live session can read `notes/ideas.md` without another question, even after reloading the page. OMP still asks before writing to that folder, reading a sensitive file or entering `notes/archive/`. A new session starts without that grant.

- In the web interface, use **Review** inside the session to see the full request. **Approve once** runs it once. **Allow for this session** covers routine calls to the same tool. For individual file reads, writes and edits, it covers ordinary files directly in the folder shown. Each tool and folder needs its own approval. Sensitive files, ambiguous requests and irreversible steps still ask. A session approval ends when the live agent stops or another owner contributes to the session. It never changes the computer’s sandbox or the agent’s own permissions. **Skip** refuses the request. You can answer a question with a click or the keyboard.
- **Command line:**

  ```sh
  eva session allow                   # the only pending approval of the only session that needs you
  eva session allow <ID> <REQUEST_ID> --session
  eva session deny <ID> <REQUEST_ID>
  eva session answer <ID> "Use the main branch"
  eva session answer <ID> branch=main remote=origin
  ```

  With no request id, `allow` and `deny` act on the only pending approval; when there are several, Eva lists them and asks which one. With no session id, they use the only session that needs you. `answer` takes plain text, or `key=value` pairs for a question with several fields.

## Talking to a running session

| What you want | Web interface | Command line |
|---|---|---|
| Send a message. When the tool is busy, it waits for the end of the current turn. | **Send** | `eva session send <ID> <TEXT>` |
| Add a follow-up for after the current turn. | **Queue** (`Enter` while a turn runs) | `eva session queue <ID> <TEXT>` |
| Change direction now, inside the running turn. | **Steer** (`Alt+Enter`) | `eva session steer <ID> <TEXT>` |
| Stop the current turn. The session stays open. | **Stop turn** or **Stop** (`Esc`) | `eva session stop <ID>` |
| Close the session for good. | **End session** | `eva session end <ID>` |

`eva session ls` lists sessions, `eva session show <ID>` shows one with its latest events, and `eva session attach <ID>` follows it live in the terminal (leaving does not end it). Both load the most recent part of a long session first.

## When Eva restarts or updates

A Work session runs inside Eva's service. When Eva stops, restarts or updates, its open sessions stop too. Nothing is lost:

- The sessions show as **interrupted**. Their history stays.
- Approvals and questions that were waiting are dropped, and the session says how many expired.
- To carry on, press **Resume**, or just send a message: Eva starts the tool again in the same folder with the same preset, trust mode and sandbox setting, reopens the tool's own session so it remembers the conversation, and then delivers your message. From the command line: `eva session resume <ID>`, or `eva session send <ID> <TEXT>`. This works for tools that can reopen their own session; omp can.

A session whose tool stopped on its own shows as **failed** with a short reason. It can be resumed the same way when the tool supports it. A session you ended stays ended.

## The project sandbox

Each project has a **Sandbox** switch. It is off by default. When it is on, Eva starts that project's Work sessions inside the operating system's sandbox: Bubblewrap (`bwrap`) on Linux, `sandbox-exec` on macOS.

Inside the sandbox the coding tool:

- can change files only in the project folder, in private temporary space, and in its own working folders (for omp, `~/.omp/agent`, where omp keeps its sessions and databases);
- sees the rest of the computer read-only;
- cannot see `~/.ssh`, `~/.aws` and `~/.gnupg`;
- cannot see Eva's own private folders: Eva's data folder (`EVA_HOME`, by default `~/.eva-runtime`, with Eva's sign-in token in `secrets.env`, its database `eva.db` and its control socket `eva.sock`), its older name `~/.eva`, the workbench's folder `~/.workbench-cli` with its key store, and `~/.config/eva-gates`;
- can still use the network, because the models need it. Eva's own web address still needs Eva's sign-in token, which the tool cannot read from `secrets.env`. If you give Eva its token in an environment variable instead (`EVA_API_BEARER_TOKEN`, for example in a container), Eva removes that variable before starting the coding tool.

A session that works in a separate Git work copy (`--worktree`) works in a folder inside Eva's data folder. The sandbox shows that one folder and keeps the rest of Eva's data folder hidden.

Turn it on or off in **Work → Options**, in **Projects**, or from the command line:

```sh
eva project sandbox web-app on
eva project sandbox web-app off
eva project add ~/code/web-app --sandbox
```

If the sandbox is on and this computer cannot provide it (no `bwrap` on Linux, or native Windows), Eva does not start the session at all (`409 sandbox_unavailable`); it never runs it without the sandbox. See [Safety](safety.md#per-project-os-sandbox).

## Limits worth knowing

- **omp's own settings come first.** omp reads its settings from `~/.omp`. If they allow a tool to run without asking, omp runs it without asking Eva, whatever the trust mode says. Eva does not read or change those settings.
- **omp approves reading on its own.** Reading and searching files never reach Eva as a request, so they never appear as approvals, in any trust mode.
- **Without the sandbox there is no wall.** The tool runs as your user account and can reach anything your account can. The trust mode decides what asks first; it cannot stop a command once you allowed it.
- **The sandbox makes omp's own settings writable.** omp keeps its settings in the same folder as its sessions, `~/.omp/agent`, so a tool inside the sandbox can change them.
- **A work copy cannot stage or commit inside the sandbox.** Git keeps a work copy's index and history in the project's own `.git` folder, which the sandbox keeps read-only. Commit from outside the session, or work without `--worktree` when the sandbox is on.

## For app builders

Routes, fields and events are in [Newer daemon API routes](api-newer.md).
