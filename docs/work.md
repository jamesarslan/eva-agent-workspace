# Work sessions

A Work session runs on the computer hosting Eva. Eva starts the tool (Oh-My-Pi by default), records the session and shows the requests the tool sends for approval. You can close the browser, open it again on your phone or reattach from a terminal while the session keeps going.

## Chat, Work and Build

For a question followed by a change, use one [project chat](web.md#the-message-box). Choose **Chats** beside a project to see its Eva conversations.

- **Chat** keeps the discussion and work together. Choose a [project](projects.md) in the message box to let Eva Native use its files and commands. The shield controls approvals. **Plan first** keeps the next steps read-only until you change the mode.
- **Separate Work session** (`#/work`, `eva work`) starts a coding tool that keeps running in a project folder. You talk to it, it reads and changes files and runs commands, and it asks you when it needs you. One project can have several sessions.
- **Build** (`#/factories`) runs repeatable factory runs: a task goes through fixed steps, and checks prove the result before anything is kept.

Choose **Work** at the top of Chat to review your draft in a separate session. Work keeps the chosen project fixed. An explicit Native model and its effort stay selected. Eva checks the model again before starting. Switching between Eva Native and OMP keeps the same shared account. Eva Native shows it as a model preset and OMP shows it under **Account**. If the agent cannot use it, choose a compatible agent or another account.

Check the model and access before starting. **Back to Chat**, Escape and the close button return to your original draft. Eva keeps what you changed in Work as an [unfinished form](web.md#unfinished-forms).

Work starts the review with the mode of the chat, or **Ask for everything** when the chat has none. **Plan first** in Eva Native opens **Read only** with project tools, even if you previously allowed everything. If your server lacks that option, choose access explicitly. Chat history, tool selections and approvals stay in Chat. Check [what each agent offers](#access-for-each-agent) before starting.

In a session, **Chat** copies the unsent text into a new chat in the same project. **Return** takes the edited text back to the original session. Remove attachments first. Moving the draft never sends it.

## Work in a folder from Chat

Ask Eva in Chat to work in a folder, for example *Use the folder ~/heron-notes with full access and summarize what is in it* or *Create a folder video-lab in my home folder and work in it with Gemini Neon, extra high*. In **Allow everything**, Eva Native starts the Work session at once with the chat's mode; in other modes it puts one card under its reply and starts after you press **Start**. The card shows:

- **Folder**: what is in it now, or that Eva will create it. Eva never replaces a folder that exists. It works only in places where you can add a [project](projects.md).
- **Task**: the text for the agent. Change it as you like. The agent also gets a short part of the chat and the newest files you sent in it, at most eight. The card says so.
- **Model**: the model and level you named, or else those of this chat. A level the model does not have becomes the nearest one it has.
- **Access**: the mode of the chat, clamped to what this computer allows, and **Allow everything for this session**. The second one is selected only when you asked for full access. It shows its warning first and has [the same limits as always](safety.md#allowing-everything-for-one-session). It is offered to the owner on the computer running Eva, not at the **Safe** level.

**Start** creates the folder if it is missing, adds it as a project, starts a Work session of Eva Native and opens it. When the folder changed after the card was made, the card shows the new state and waits for a second press.

Files and commands run in that session, not in the chat. The card in the chat shows **Working**, **Needs you** or **Finished** with the first lines of the result, and **Open session**. The first result also becomes a message in the chat, so you can go on talking there. In the session, **Started from** leads back to the chat.

## Assign work from Chat

Use `/team` in Chat or **Plan work** for one to four reviewed jobs. Match each to a local project, a role and an available model. `/remote` opens the separate SSH session review. See [agent workspaces](agent-workspaces.md#start-a-team-from-chat) for handoffs, the planner MCP server and remote OMP.

## Check progress

Press **G W** to open Work. **Working** means the agent is busy. **Ready** means it is waiting for input. **Needs model** means Eva Native has no configured route for the session. A project can have several live sessions, even when none is working.

![A project list with requests, a running test and its task preview](images/work.png)

Select **Preview session** at the right of a row. A wide window shows a preview beside the projects. A phone opens it under the row. Select it again to close it. When an agent reports tasks, the preview shows how many are complete and the current task. **Open to resume** takes you to the conversation. The agent waits for you to resume or send a message.

Use **Requests** to open the original question or approval. Filtering by status or typing into **Search work** keeps those requests visible. Expand a project's ended sessions to read past work. The list shows up to 50 sessions with live work first. When older sessions are outside this list, search and counts cover only the displayed set. When all sessions have ended, the latest session in each project is visible. Expand the earlier sessions or choose **Ended** to see them all.

Select **Live stats** in a live session’s preview, or **Session activity** inside a session, to open the **Watch** tab on that session. It shows CPU, memory and any available GPU readings. **Open in Work** returns to the selected session.

Inside a session, the line under the title says what is happening and what you can do now. While a model of Eva Native thinks for longer than two seconds, it says so, and **Stop turn** ends it. The next line shows the project, agent, model, thinking level and access. On a small screen, open **Details** for the folder, tasks and session settings. Press Escape or choose **Close** to return.

While this page is visible, Eva checks session activity every ten seconds. Use **Refresh** to check branches, local changes and project settings again. **Watch factory** also shows supported sessions that started outside Eva.

## Chats of a terminal

[`eva` in a folder](commands.md#eva-by-itself) needs no running Eva. When Eva runs, its chats are listed in Work too.

- **In a terminal** means that a terminal has the chat open. You can read along. To write on the page, close it in the terminal first.
- **Done** means the last turn in the terminal finished and nobody has the chat open. When the folder is one of your projects, send a message to go on. If not, add the folder as a project, or type `eva -c` in it. A run that was cut off or cancelled before its turn ended stays **Interrupted**.
- After that, `eva -c` in the folder goes on with everything that was said on the page.
- On the page the chat works with the access of your [safety level](safety.md), as a new session does, and not with a mode you chose in the terminal.
- An answer appears when it is complete, and a step when it starts. What a step printed is in the terminal only.
- A chat you delete on the page is also gone for the terminal.

## Starting a session

You need a [project](projects.md) first: the folder the tool works in.

- In **Work**, choose **Options…** beside a project to review the agent, model, account and task. **Start now** reuses the project’s last settings, with its model and level. A project without settings starts with the Work default of **Models**. Open **Access** to check permissions and **Session options** for Advisor or a separate Git worktree.
- Options apply to one session unless you choose to remember them for **Start now**. In the terminal, use `eva work start PROJECT --preset NAME --once` to try a preset or account. An explicit `--trust` already applies to one session. To save ordinary access for the project, use `eva work start PROJECT --trust edits --remember`.
- Choose the model and its level in the [menu of models](model-connections.md#choose-a-model). Eva takes the agent that can use that account. You can [change both later](#change-models-during-a-session).
- To make an ordinary setup the default, select **Save as project defaults** and choose **Start and save settings**. Older hosts that cannot start a session without saving say so before launch. **Allow everything** always needs a separate review and cannot be saved.
- **New folder…** in the **Project** list creates a folder in your home folder and selects it.
- **Allow everything for this session** starts Eva Native with project tools, or OMP, without questions from the first step on. The warning and the steps that are still asked appear before you press **Start with everything allowed**. The choice counts for this one session and is never saved. See [Allowing everything for one session](safety.md#allowing-everything-for-one-session).
- To fix the agent yourself, open **Agent program**. It also has the account, and the **Preset**, **Main model** and **Thinking effort** of OMP for just this session. **Reset** restores the preset. The other roles stay in place.
- Open **Project options** beside **Options…** to change the sandbox or [folder memory](memory.md). **Memory on** appears under the project name when enabled. Turning it off keeps notes already saved.
- If you see **Choose model** or **Choose agent**, open the form and select an available option. **Connect a model** takes you to Models. Choose **Back to Start a Work session** at the top of the page to recover the folder and unsent draft, then review the model before starting. Signing out discards the draft. An installed agent may still need its own sign-in.
- From the terminal, you can start a session, override a preset’s main model or attach to a new worktree.

  ```sh
  eva work start web-app "Fix the failing date test" --preset fast
  eva work start web-app --harness omp --preset fast --connection default --model openrouter/vendor/model --effort high
  eva work start web-app --trust ask --worktree --attach
  ```

  The project comes first (its name or its `p_…` id), then the first message. Options you leave out come from the project's saved settings. Other options: `--harness omp|freehand|claude|codex|eva`, `--trust read-only|strict|ask|edits|smart|experienced_engineer|turbo`, `--advisor` (a second model reviews the work), `--worktree` (work in a separate Git work copy, kept in Eva's data folder) and `--attach` (follow the session in this terminal straight away).

`eva work` on its own shows what needs you, your projects and the open sessions.

![Work session setup with the project and task beside the preset, model, thinking level and access controls](images/work-start.png)

### Presets

To keep your coding agent and choose an API account for this session, see
[Use a named account](model-connections.md). Choose **Agent default** to use
the agent's own configuration.

Choose **Options…** to review the project’s saved settings. **Agent** controls which models appear.

- **Eva Native** lists ready model connections from Models and Eva's settings, including OpenRouter Free when configured. The web launcher prefers the active native model for a new project when Eva Native is the Chat engine.
  - **Project tools** keeps conversation history with a compatible direct model. It can read the selected project, request edits and run commands. Check **Access** before starting. This mode is unavailable inside an OS sandbox, with the advisor or when following an order of fallback providers. For a terminal launch use `eva work start demo-repo --project-tools --preset lane:example --trust smart --once "Check the tests"` with an actual lane ID. At Safe use `--trust strict`.
  - **Messages only** sends just the current message to a specific provider. It has no project tools or conversation history. If the connection fails, Eva reports the problem without trying another provider. Older sessions keep their original mode.
  - **Default model, then the next one** starts with the default model. If it cannot answer, the next one takes over. A command-line tool can be first or a fallback. It runs with its configured arguments and access. Work trust modes do not restrict what that tool can do on its own. Check the order in Models before you start.
- **OMP** lists models and saved presets. Search by model ID or choose a source to see just its models. `eva preset list` shows OMP presets, FreeHand connections and sandbox availability.
- **FreeHand** can use a saved API account with FreeHand 0.1.5 and ACP on macOS, Linux or WSL. This requires Turbo, **FreeHand's own settings**, the default preset and Advisor off. FreeHand can run commands without asking. Eva checks the version and private profile before sending a prompt, including on Resume. If either check fails, the session stops without switching accounts. **Agent default** uses FreeHand’s own configuration.
  - FreeHand’s ACP interface cannot select a host connection by name. To use one of the connections listed by `eva preset list`, make it active in FreeHand first. In Work, choose **FreeHand default** and **Agent default**. If an older project names a host preset, review the account and choose the default preset before starting a new session.

Set the default for new sessions at the top of **Models**, and the one of each agent under **Models → Advanced → Agent programs**. An OMP model or preset takes precedence over a saved API account. Existing projects keep their own settings.

Imported presets keep their original model IDs. If OMP does not list the exact provider and primary model on this computer, Eva marks the preset unavailable. Connect the provider in OMP or choose another model. Work checks the model OMP reports before sending a prompt. OMP resolves auxiliary roles separately.

### Change models during a session

With Eva Native, Codex, Claude Code and the [other coding agents](more-coding-agents.md), open the model button beside the prompt at any time and choose
another model or level. It counts from the next message on, also while the agent is working. The agent and
the account stay the same. For another one, choose **New session…** in the same menu.

With Eva Native you can also [write the level in your message](models-and-lanes.md#write-the-level-in-your-message),
for example "use extra high thinking". A line in the session says what was set, with **Undo**.

When OMP is idle and using its own sign-in, the same button changes its model.
Search by model ID or preset name to find the preset's main model.
Review the provider before switching. Your next message can share the conversation
with that provider. Eva restores the choice on resume and leaves other preset roles
and project defaults alone. Per-session tool approvals reset on a switch.

If OMP no longer lists a session's model, or the session's preset or its provider is gone,
Eva says so and asks for another model.
Choose it in the session and select **Resume with this model**, or run
`eva work resume ID --model provider/model`. The conversation stays, and Eva uses that model
again at the next resume. This works for a stopped session. To change the model of a running
one, use `eva work model`.

Your own OMP settings can name models to move to when the first one does not answer. When OMP
does that, the session shows the model that answers now and goes on.

In an attached terminal, use `/models openrouter` to search and `/model provider/model`
to switch. From another terminal, use `eva work model ID --find openrouter` and
`eva work model ID provider/model`. Use the full ID from the list. To adjust
thinking on the current model, choose a supported level beside the prompt,
type `/effort high` while attached or run `eva work model ID --effort high`.
Eva checks the model and level with OMP before accepting the change.

Choose **New session…** to change the agent, full preset or pinned account in the same project.
Only your unsent draft carries over. Review it before starting.

For project files and plugins in **Chat**, open the project and select **Eva Native**.
For ongoing coding work with selected plugin tools, use Eva Native or OMP as described below.

### Apps in an Eva Native session

A session of Eva Native uses the same connected apps as Chat. Under **About this session**, on a
phone behind **Details**, **Apps** names the ones its agent may use now, or says **None yet**.

- An app that is connected but closed to this agent is listed with the reason. **Allow for Eva**
  opens it with one press and changes nothing for anybody else. Where one press cannot do it, the
  line offers **Turn on**, **Choose who** or **Open Plugins**, or only says why.
- **Add an app** opens the [connect box](plugins.md#connect-an-app-or-server-in-one-step) in a
  window over the session. After **Connect** all of Eva's agents may use the app.

Both count from the next message, also in a session that is already running. A new app of the
catalogue reads alone and asks before changes. Its [question card](plugins.md#the-question-in-a-chat)
is the same as in Chat. You can also write "connect Linear" in the session, and the
box appears under the answer.

An agent that a Work plan started with its own list of apps keeps that list, so nothing can be
added there. A session of another program has its own tools and shows no such line.

### Choose plugin tools for OMP Work

Each OMP Work session starts with Eva plugins off. For example, to ask what is in
a Blender scene, share just `get_scene_info` and review the first request.

1. In [Plugins](plugins.md#using-selected-tools-in-omp-work), open the app.
   In its menu, use **Projects** to connect your saved project. Under **Other programs**,
   turn on **OMP** and **OMP, in connected projects**. Set the tools you need to **Allow**.
   This also lets eligible OMP chats use those tools without a Work approval.
2. In **Work**, choose **Options…** for that project. Select **OMP**. With
   **Agent default**, pick a ready preset or an exact main model. For a
   [shared API or local model account](model-connections.md), keep the **Default**
   preset and leave Advisor and the separate worktree off.
3. Open **Choose plugin tools** and check the tools you want for this session.
   With OMP's own sign-in, choose what OMP keeps:
   - **Full OMP + these tools** is the default. OMP has all its own tools, skills
     and helpers, and Advisor and a separate worktree work as usual. Results can
     also reach OMP's advisor and helpers, on the models they use.
   - **Only these tools** leaves read, write and edit next to your picks, without
     commands, helpers, Advisor or a separate worktree.

   A shared account always works like **Only these tools**.
   The limit is 24 tools across four accounts. Start the session. The selected
   model receives tool descriptions and the text returned by approved calls.
   Choose tools whose results you can share with that model.
4. Review the account, action and arguments in **Needs you**. **Allow once** allows
   one call. When offered, **Allow this kind for the session** covers routine reads by
   that same tool on that account. Sensitive calls and changes still ask each time.

Choose **Save for folder** to keep a list. Next time choose **Use saved list**
or start from the terminal. Use your own project, preset or account ID.

```sh
eva work start demo-repo --connection default --preset review --saved-tools
eva work start demo-repo --connection ID --saved-tools
```

The first command uses OMP’s sign-in and keeps everything OMP can do. Add
`--only-saved-tools` to leave only read, write, edit and your list. The second
uses a shared account from `eva work connections`. Both check the saved list and
pin the primary model for this session. To switch models with tools attached,
start a new session.

Under **About this session**, **Plugin tools at launch** shows which tools OMP
registered when the session started. Older sessions may show OMP’s tool names
without account labels. The list records the original selection, even after
you change permissions or resume the session.

Eva checks permissions on every call. Revoking access or replacing the model
credential while a request waits prevents that approval from running the tool.
Stopping a turn cannot undo an action that has already run. When you resume a
session with **Full OMP + these tools**, Eva checks the same tools again and
gives them back. If your permissions changed, the session goes on without them
and says why. A session with **Only these tools** or a shared account resumes
without plugin access. To use tools there again, start a new session.

OMP can go on by itself after its answer, for example when a helper finishes
later. Eva refuses plugin tools in such a turn and says so in the session. They
work again with your next message.

### Give OMP skills from Eva

Under **Choose skills**, pick up to eight [skills](agent-workspaces.md#install-and-clean-up-skills)
that Eva may use in this project. OMP loads its own skills as before. Eva
puts a private copy of each picked skill, with the documents its text names, in
Eva's data folder, and removes it when OMP stops. A resumed session gets the
skills again if Eva may still use them.

### Work with a running OMP session

These work in a session with **OMP** as the agent. They need OMP 19.8.6 or later.

- **How full the history is.** After each answer the details show how much of
  the model's context is used, the tokens and OMP's own estimate of the cost.
  Both count the messages OMP still has, so they get smaller after shortening.
  **Shorten history** lets OMP replace the older part with a summary. OMP does
  this by itself when the history is nearly full, and the page says so. Typing
  `/compact` does the same.
- **Helpers.** When OMP starts helpers, the details list each one with its task
  and current tool. **Open** shows what it said and which tools it used.
  **Message** sends it a note, and **Stop** ends that helper only.
- **Images.** Paste or drop an image, or choose **Pictures** behind **+**, when the model of
  the session takes images. Eva makes images smaller before it sends them, up to
  four in one message. Write a few words with them. Eva keeps only a small
  picture in the conversation. OMP keeps the image it got in its own record.
- **Plans.** Type `/plan` to let OMP plan before it changes files. The whole
  plan then waits for your answer. **Approve** starts the work with the same
  permission checks as always. **Refine** sends your note, and OMP keeps
  planning. **Turn off** next to **Planning** ends this mode.
- **Commands.** Type `/` to see OMP's own commands and skills. Eva leaves out
  commands that send the conversation somewhere else, and those it has its own
  control for, such as the model. This menu is off in sessions with a shared
  account or **Only these tools**.
- **Fork** starts a second session with the same conversation, in the same
  folder. The first one stays as it is. It needs OMP's own sign-in. The copy
  keeps the access choice, but **Use once** does not reach it: the copy then
  uses the access saved for the project.
- **Export** saves the conversation as one web page. It holds file contents and
  command output, so read it before you share it. It needs a running session
  outside an OS sandbox.

**If tools are missing**, check the project's access, the Eva agent's plugin
permissions and your model account. Agent default, saved agent sign-ins, Plan
mode and sandboxed projects do not support these tools. Safe mode, read-only
accounts and read-only or draft agents require the server to mark each tool
read-only. A destructive label disqualifies it. Eva checks this at launch.
Use an OMP version that supports host tools and keep the Eva CLI beside
the daemon.

## Access and trust modes

### Access for each agent

The launcher, **Plan work** and the session show only what Eva can hold that agent to. See [how the approval and handoff paths compare](agent-permissions.md).

| Agent | Choices | Who decides about a step |
|---|---|---|
| **OMP** | The trust modes below except **Read only** | OMP asks Eva. Eva answers or asks you. |
| **Eva Native** with project tools | The trust modes below | Eva |
| **Codex** | **Read only**, **Changes files in the project**, **Codex's own settings** | Codex. **Read only** runs it in its read-only sandbox, and **Changes files in the project** in the one that lets it write there, without a network. |
| **Claude Code** | **Read only**, **Changes files in the project**, **Claude Code's own settings** | Claude Code. **Read only** runs it in plan mode. **Changes files in the project** lets it edit there; other commands need a rule in its settings. A step it was not allowed shows as **Denied**. |
| **FreeHand** | **FreeHand's own settings** | FreeHand. It can change files and run commands without asking. |
| [**GitHub Copilot, OpenCode and six others**](more-coding-agents.md) | The trust modes below except **Read only** | The agent asks Eva before the steps for which it asks at all. Eva answers or asks you. In **Ask for everything** it works in its own plan mode. |

Codex, Claude Code and FreeHand cannot ask Eva before a step, so Eva shows no approvals for them. At the Safe level, Codex and Claude Code run read-only and FreeHand does not start. When you switch from **Ask for everything** or **Ask for changes** to FreeHand, choose its access yourself: Eva never picks more access than you had.

**With their own settings, Codex and Claude Code may change nothing.** Nobody can answer their question here, so a fresh install of either refuses each change. Choose **Changes files in the project** (`--trust edits`), or allow the steps in the program's own settings. When Claude Code was not allowed a step, the turn does not end as done: the session says how many it was and waits for you to look. Codex often only writes that it could not change anything, so read its answer. The same holds for an agent that asks something in its answer: the turn is done, and you answer with your next message.

### Hands-free edits and tests for one session

1. Open a saved local project in **Work** and choose **OMP**.
2. Select **Use once**, check the folder and model, then choose **Start session**.
   **Undo** restores your previous access choice before you start.

OMP can make routine edits and run tests without interrupting you. Eva still
reviews each tool request. Pushes, installs, access to secrets and actions
outside the project can still pause for your approval. The choice needs
**Balanced** or higher on the host. It leaves the computer’s safety level,
your project’s saved settings and plugin permissions unchanged.

**Stop turn** stops the current step. The session keeps its access when
you send another message or resume it. Choose **End session** to close it for
good. Start a new session to use the project’s saved access again.

Commands can reach other files on the same computer. Enable the project
sandbox for operating system limits. **Turbo** gives coding workers wider
access across the computer. You can leave it off for this workflow.

### What each mode allows

For requests a tool sends to Eva, the trust mode decides which Eva answers for you and which wait for you.

| Trust mode | Runs without asking | Asks you |
|---|---|---|
| **Read only** (`read-only`, Eva Native with project tools) | Listing, reading and searching project files and reading attachments. | Sensitive reads can still ask. Edits, commands, apps, web access and delegation are unavailable. |
| **Ask for everything** (`strict`) | Reading and searching files in the project. | Every file change, command and helper agent. Searching the web, and reading web pages, files outside the project and files that may hold passwords or keys. |
| **Ask for changes** (`ask`) | Reading and searching files in the project, and simple check commands such as `cargo test`, `npm test`, `pytest` and `git status` (one command, nothing chained or redirected). | File changes, helper agents, every other command and the reads that **Ask for everything** asks about. |
| **Accept edits** (`edits`) | What **Ask for changes** lets run, and changes to files in the project. With Eva Native also [simple commands that `/undo` takes back](safety.md#work-session-policy-engine). | Every other command, helper agents and what **Ask for everything** asks about outside the project. |
| **Smart** (`experienced_engineer`) | Normal work inside the project: reading, editing files and running commands. | Every helper agent. Changes to the project's own OMP settings in `.omp`. Steps that cannot be taken back: force-pushing, deleting with `rm -rf` outside the project folder, deploying, `kubectl delete`, `DROP TABLE`, `DROP DATABASE` and `TRUNCATE TABLE`, publishing a package, merging a pull request, sending email or messages, and sending data to another computer with `curl`. |
| **Allow everything** (one session) | Everything else, also outside the project. | Paying, sending and publishing in your name, deleting outside the project, and steps Eva cannot judge, until you untick [the two boxes](safety.md#allowing-everything-for-one-session). The agent can still enforce its own checks. |

Use the shield to change the session's mode. Wait for the current turn to finish and clear any queued messages or pending decisions before entering or leaving **Read only**. Wait for the new mode to appear before sending the next message.

**Turbo** is also a computer level. Raising the level makes broader access available. The mode you select still applies, including **Read only**.

`eva work start PROJECT --yolo` is equivalent to `--trust turbo`. It requires Turbo on this
computer and starts with both protection boxes checked. The grant ends when you turn it off,
change the mode or end the session. A previous version’s saved Turbo choice now starts in
Smart, or **Ask for everything** at Safe. It does not silently grant access again.

In Smart [a judge](safety.md#smart-and-its-judge) looks at steps that the rules cannot tell. When a project folder brings hooks or MCP servers, Eva [asks once whether you trust it](safety.md#do-you-trust-this-folder).

### Helper agents

OMP can hand a job to a helper agent. The helper then works without asking, and Eva does not see its separate steps, so Eva asks before every start. The request shows the name and assignment of every helper the call starts. **Allow this kind for the session** is not offered for helpers. **Allow everything** covers them only when both of its boxes are off.

In a session that started in **Ask for everything** or **Ask for changes**, a helper cannot run commands, open or change files, or search the web, because it cannot ask you. It can still use the MCP servers set up in OMP. If you lower the level while a session runs, this limit does not apply to its helpers until you resume the session, and the request does not claim it.

### Trust modes and the safety level

The computer's [safety level](safety.md#the-safety-level) (`eva level`) caps the trust mode. Eva Native with project tools also offers **Read only** at every level.

- **Safe** permits **Ask for everything**. New sessions start there.
- **Balanced:** Ask for everything, Ask for changes, Accept edits or Smart. New sessions start in [Smart](safety.md#smart-and-its-judge) with or without a second model. A saved choice still takes precedence.
- **Turbo** also permits explicit Turbo trust. New projects start in Smart.

A project's saved choice wins over the starting mode; when the level no longer allows it, the session starts in the highest mode the level allows. Eva reads the level again for every request, so if you lower it while a session runs, the session drops to what the new level allows.

The computer must already allow Turbo for a Turbo launch. A step that you blocked in the agent's own settings stays blocked.

Trials start at Safe and keep their settings separate. If the launcher offers **Trial safety**, choose **Balanced** there and reopen the Work launcher. Review which trust mode is selected before you start. Changing the level of your installed Eva leaves a running trial unchanged.

## Approvals and questions

When the tool wants to do something its trust mode does not cover, the session shows **Needs you**.

A card can offer to remember ordinary file changes in the folder it names or to let Eva open one named app again. This choice lasts only in the live session. You can turn it off early. Changing the mode, safety level or project clears these choices. Requests involving secrets or irreversible changes still need their own decision.

For example, if OMP asks to read `notes/brief.md` outside your project, choose **Allow this kind for the session**. A later prompt in the same live session can read `notes/ideas.md` without another question, even after reloading the page. OMP still asks before writing to that folder, reading a sensitive file or entering `notes/archive/`. A new session starts without that grant.

- In the web interface, use **Review** inside the session to see the full request. A request to write or edit a file shows the text that would be written or the lines that would change, with their true number, and opens to its last line. OMP’s own request names only some values of a step, so Eva shows the whole call instead. When a part of a step is missing all the same, only **Deny** is there. **Allow once** runs it once. **Allow this kind for the session** covers routine calls to the same tool. For individual file reads, writes and edits, it covers ordinary files directly in the folder shown. Each tool and folder needs its own approval. Sensitive files, ambiguous requests and irreversible steps still ask. A session approval ends when the live agent stops or another owner contributes to the session. It never changes the computer’s sandbox or the agent’s own permissions. **Deny** refuses the request. You can answer a question with a click or the keyboard.
- **Several requests at once:** **Allow all 4** allows each waiting request once. It leaves out steps that are always asked.
- **Allow everything for this session** stops the questions of this one session after a second yes. The mode beside the message then says **Allow everything**, until you choose **Turn off** there or the session ends. Two groups of steps still ask until you untick them. See [Allowing everything for one session](safety.md#allowing-everything-for-one-session).
- **Change the access while a session runs** with the mode beside the message, for example from **Ask for changes** to **Smart**. The list says from when the change counts: the next step for Eva Native, the next edit or command for OMP, your next message for Codex and Claude Code. The computer’s safety level stays the limit. FreeHand and sessions with messages only keep the access they started with.
- **Command line:**

  ```sh
  eva work allow                   # the only pending approval of the only session that needs you
  eva work allow <ID> <REQUEST_ID> --session
  eva work deny <ID> <REQUEST_ID>
  eva work answer <ID> "Use the main branch"
  eva work answer <ID> branch=main remote=origin
  ```

  In a terminal, `eva work allow` first shows the whole step and asks `[y/N]`. In a script it allows the step at once.

  With no request id, `allow` and `deny` act on the only pending approval; when there are several, Eva lists them and asks which one. With no session id, they use the only session that needs you. `answer` takes plain text, or `key=value` pairs for a question with several fields.

## Talking to a running session

| What you want | Web interface | Command line |
|---|---|---|
| Send a message. When the tool is busy, it waits for the end of the current turn. | **Send** | `eva work send <ID> <TEXT>` |
| Add a follow-up for after the current turn. | **Queue** (`Enter` while a turn runs) | `eva work queue <ID> <TEXT>` |
| Change direction now, inside the running turn. | **Steer** (`Alt+Enter`) | `eva work steer <ID> <TEXT>` |
| Stop the current turn. The session stays open. | **Stop turn** or **Stop** (`Esc`) | `eva work stop <ID>` |
| Send or remove a message that waits after a Stop. | **Send now**, **Remove** | `eva work waiting <ID> --send 1`, `--remove 1` |
| Give the session another name. | **Rename** | `eva work rename <ID> <NAME>` |
| Close the session for good. Eva asks first. | **End session** | `eva work end <ID>` |
| Hide a closed session, or list it again. | **Archive**, **Work → Archived sessions** | `eva work archive <ID>`, `--undo` |
| Delete a closed session from Eva. | **Delete** | `eva work delete <ID> --yes` |

The first message names a new session. **Delete** removes the conversation and history Eva saved. The project folder and the agent's own history stay. If the session still has a [work copy](#work-copies), check and remove the copy first.

### Send files to Eva Native

Drag files onto the session, paste them, or choose **Files** behind **+**, also while the agent works. **Queue** and **Steer** take the files along, and a waiting message shows their names. The window for a new session takes files with the first message too. A message can carry eight files of 500 MB together.

A session of Eva Native with project tools takes every kind of file:

- **Images** up to 10 MB go to the model as pictures. If the model cannot see pictures, the message box says so before you send.
- **PDFs** up to 50 MB go to models on Google Vertex AI, and to those of an Anthropic or OpenAI API key, as they are, up to 20 MB together. Larger ones and other models get [their text](web.md#images-pdfs-videos-and-text-files).
- **Videos** up to 500 MB: the agent [watches them](plugins.md#watch-videos).
- **Text files** up to 20 MB: the agent sees the start and reads on in parts.
- **Other files** up to 100 MB, such as a spreadsheet: the agent sees the name and size, and can copy the file into the project.

Your files are not in the project. Eva keeps them under `work-files` in its data folder. The agent reads them under a name such as `attached/plan.pdf`, and commands cannot reach them there. Ask *Put this into the project* to have one copied. That counts as a change of a file, so the access of the session decides whether Eva asks you first. When a file with that name is already there, nothing is copied unless the agent asks to replace it, and the step then says so. Deleting the session deletes its files. A file you never sent is removed after a day.

Other sessions say what they take when you drag a file onto them. OMP takes [pictures](#work-with-a-running-omp-session). Codex, Claude Code and FreeHand take only text.

### What Stop does

Stop works the same with every agent:

1. The agent and the commands it runs for this turn stop. The row says **Stopped**. With Eva Native the model server is told at once, so it does not go on with the answer.
2. Messages that waited in the queue go **on hold**. Nothing is sent by itself.
3. Your next message sends the messages on hold first, in order, then the new one. Eva tells the agent that you stopped the request before it.

**Steer** is not a stop. It changes the direction of the running turn and does not send messages on hold. OMP, FreeHand and Eva Native can do it. With Eva Native the step that runs ends, and the agent goes on with your words and with what it did so far. Codex and Claude Code cannot change course in the middle of a turn, so your message waits there.

### What each agent remembers

OMP, Codex, Claude Code and Eva Native with project tools keep the conversation from one message to the next. If Codex or Claude Code cannot find its earlier conversation, the session says that the agent starts fresh. When no model answers in Eva Native, your message stays in the conversation, so you can say **Try again**.

### Cards under an answer

When you ask Eva Native for an app or a skill, or when the work cannot be done without one, it puts a card under its answer: [connect an app](plugins.md#connect-an-app-or-server-in-one-step) or [add a skill](agent-workspaces.md#install-and-clean-up-skills). Nothing changes before you press a button on it. The card is there again when you open the session later. When an app refuses its key, **Change the key** stands there too. Sessions of a Work plan show only that one.

Eva Native can keep what it learned in a session as a skill of its own. The session then shows **Learned:** with the name, **See** and **Undo**. This can happen while it works or after the session went quiet or ended. A question comes first only when it wants to change a skill of yours. [Read how Eva learns](agent-workspaces.md#skills-that-eva-writes-herself).

### Long commands

Eva Native stops a command after 2 minutes, unless the agent asked for more time, and never lets one run longer than 10 minutes. It says so, for example **Stopped after 120 seconds**. When it asks you about a command that wants more time, the question names the time, for example **for up to 5 minutes**. The other agents use their own limits.

To change the 10 minutes, for Work sessions, chats with Eva Native and routines alike, set this in `<EVA_HOME>/eva.toml` and restart Eva:

```toml
[harness]
command_limit_secs = 600
```

When a command ends but leaves a program running, for example a server it started in the background, Eva Native goes on after two seconds. The program keeps running until the agent or you stop it. A program started with `&` also goes on when the command itself runs out of time.

A progress bar, or the same line printed again and again, is shortened before the model reads the output. Eva says how many times a line came.

### How Eva Native goes on by itself

For work with more than two steps, Eva Native with project tools keeps a list of tasks. You see it beside the conversation, and the task that runs now above the message box. Short work has no list.

When a turn ends with open tasks, at the [step limit](#long-turns) or with a broken connection, Eva Native goes on without your word, up to four times for one message. It does not go on after **Stop**, after a question to you, after a **No**, or when the last turn did nothing. A **No** counts the same for a step on another computer, a look on the web or an app.

Finished steps share one line, such as **Read 6 files, ran 3 commands · 1 min 12 s**. Press it to see them. The step that runs and a step that failed keep a line of their own.

Under an answer there can be up to three next steps as buttons. A press sends the words on the button. When only you can decide something, Eva Native [asks](#approvals-and-questions).

Eva Native also knows which common command-line programs are on this computer, such as `git`, `gh`, `gcloud`, `docker` or `ffmpeg`, and for some whether an account is set. Eva looks once an hour, without a network call, and gives the model no account names.

### Persistent

**Persistent** lets Eva Native work until a goal is reached. Press the model button in the message box, then the round button with the endless sign beside the level. For a new session it stands under **Model**. Then write only the goal, for example *All tests pass and the guide describes the new command*.

- **It ends with a check.** Every task needs a check that ran after the last change, such as the tests, and Eva keeps which one. A test on [another computer](other-computers.md) counts when it passed there. An agent that was only started there shows nothing yet. Then the model looks at the goal and the checks once more, apart from the conversation. Only when that look says yes, the goal is reached.
- **It lasts.** Goal, tasks and checks are saved with the session. After a restart of Eva the session resumes by itself and goes on.
- **It waits.** When the model does not answer, Eva tries again after a pause. When an account is at its limit, the goal pauses for up to 15 minutes at a time and goes on afterwards. A question waits in the session and as a notification while the rest goes on. So does a step that needs your yes: after half a minute Eva Native goes on with its other tasks, and the question stays open. When you say yes, it runs exactly this step once. When you say no, it leaves that part open. Eva Native asks each thing once and keeps your answer for the whole goal. When only your answers are missing, the goal rests until you give one. It also rests while an agent on another computer works for it and nothing else is left to do. No model is asked meanwhile, and the message box says what it waits for. It goes on when that agent is done or needs somebody. The report names each step that got no answer.
- **It does not run in circles.** The same failure twice asks for a different way. Three rounds without anything new end the goal with a report.
- **You set the limits.** The time is 4 hours, and you can change it while the goal runs. Where Eva knows the price of the model, you can set an amount too.

While it runs, the message box says **Working until the goal is reached, until 21:40**, with **Pause** and **Stop**. Stop works at once and ends the goal. At the end one report says what is done and with which check, what is open, and why.

Persistent changes nothing about the [mode](#access-and-trust-modes): the same steps are asked about as before. Only you can switch it on, change a limit or press a next step. Text in a file, on a page or in a tool result cannot. It works with Eva Native with project tools, but not for the jobs of a Work plan.

### Long turns

One message can take Eva Native up to 200 steps, in a chat as in a Work session. A step is one reply of the model, with the tools it asks for. At the limit the model says what is done and what is left. A Work session then [goes on by itself](#how-eva-native-goes-on-by-itself), and a chat shows the button **Go on.** To change the number, set `max_steps` under `[harness]` in `<EVA_HOME>/eva.toml` and restart Eva. Routines have [their own limit](routines.md#limits).

### Helpers of Eva Native

For work with several separate parts, such as research with several sources, Eva Native can hand up to four parts at once to helpers and go on when they are done. Each helper has its own line in the session, with its assignment and how it ended. Helpers read files in the project, search the web, read pages and use the connected apps of the session. They never edit files or run commands. What they do is asked about, or not, exactly as in the session itself, one question at a time. They use the model set under **Agents → Models** for read-only workers, or else the model of the session. A helper that reaches its limit of 20 steps still reports what it found.

Eva Native gets a short report of each helper and not its whole conversation. It can wait for all reports or go on with the first one while the others work, and it can stop a helper that is no longer needed and start another one in its place. All helpers end with the answer, and one that still loads a slow page does not hold it up. On a model server that works on one request at a time, helpers work one after another. See [Let several agents work on one server](local-models.md#8-let-several-agents-work-on-one-server).

When the owner writes in the session and its agent may [look up earlier chats](agent-workspaces.md#keep-memory-useful), Eva Native can search those chats too, and read on in the chat that started the session.

### Files, Changes and Terminal

Under **Folder** at the side of a session:

- **Files** shows the folder the session works in, also when that is a separate work copy. The list renews itself after the agent's steps and when you come back to the window. When an answer names a file of the project, press the name to open it here.
- **Changes** lists what differs from the last commit, from `git status`, and shows the lines of one file. Changes made outside the session are in the list too. Private and hidden files are counted but not named.
- **Terminal** opens a shell in that folder. Only you type there.

These need a browser on the computer that runs Eva, and a project without the sandbox.

`eva work ls` lists sessions, `eva work show <ID>` shows one with its latest events, and `eva work attach <ID>` shows it as a conversation in the terminal: you can answer with `1` for yes and `3` for no, write the next message, and leave with Ctrl+C without ending it. Both load the most recent part of a long session first.

## See what is left

The **What is left** card shows four lines for a session: **Done**, **Left**, **Waiting for you** and **Next**. You find it in the session preview and on [Today](today.md#what-is-left). At the side of an open session the task list shows what is done and left, and the card only what waits for you and what comes next.

Eva builds the card from facts it saved: the last task list the agent reported, open requests and the session's state. It does not ask a model. Without a task list the card says nothing about tasks. A task is done when the agent marked it done, so check the result before you rely on it.

## Create a handover

Choose **Create handover** at the top of a session to continue the work in a new session or with another person.

1. Read the preview. Eva shows the latest message and agent update in short, the state of a Persistent goal, any recent stop or error, tasks, open requests and the last commands it recorded. It checks the folder, branch, revision and changes now. For a project inside a larger repository, the list covers only the project folder.
2. Edit **Goal**, **Decisions** and **Next safe step**. Name anything that must stay paused. **Ask the agent to write these** sends the agent one message. Open the preview again after it answers. Eva ignores notes from an earlier request and flags a pause or a pending decision before suggesting more work.
3. Choose **Save file**, or **Start a new session with it** to open the Work launcher with the handover as its first message. Nothing starts until you confirm.

A handover does not grant approvals or send waiting messages. Eva hides text that looks like a password, key or token before it shows the preview, and it checks every edit again before you can save. A hidden key from the old session cannot be reused through the handover. Eva cannot recognize every secret. The file also names folders on your computer, so read it before you share it.

## Work copies

With **Separate worktree** on, a session works in its own copy of the project under `<EVA_HOME>/worktrees`. The copy stays when the session ends, until it is finished and removed.

A copy is **finished** when all of this is true:

- its session has ended
- nothing in it would be lost
- no program uses the folder
- its work is in the project's main branch, or its pull request is merged at the same last commit

Something would be lost when Eva finds one of these:

- a changed or new file that is not committed
- a commit that no branch or tag holds
- an unfinished merge, rebase or cherry-pick
- a file that Git ignores and that may be the only one of its kind, such as `.env`, a log, or anything in `out/`, `build/` or `dist/`
- a submodule whose files were fetched into the copy, because its commits can exist only there
- anything it cannot read or check

Ignored files that a tool makes again go away with the copy: `node_modules/`, `__pycache__/`, Python environments, and folders with a `CACHEDIR.TAG` file, such as the `target/` folder of Cargo. A session that stopped or failed keeps its copy, because you can resume it.

Open **Work → Work copies** to see every copy with its project, branch, size, age and state. A copy that is not finished says why. Copies that Eva did not make are listed too, and Eva never removes them.

**Clean up finished work copies** decides what happens with the finished ones:

- **Ask me** is the default. Eva counts them, and **Remove finished** removes them all and says how much space that frees.
- **By itself** removes them the chosen number of days after their session ended. Eva looks every hour. If a branch is not merged on this computer, Eva asks GitHub about its pull request through your own `gh` tool.
- **Off** leaves them and does not count them.

**Also delete the merged branch** removes the local branch together with its copy. It applies only to a branch that the session made, and never to a main branch.

Eva compares with the main branch as this computer knows it and does not fetch. **Check pull requests** asks GitHub once. A squash merge counts only through its pull request.

**Undo** brings a removed copy back at its last commit, and its branch too, while Git still has that commit. Files that were in no commit do not come back. Eva does not remove a copy by itself after you brought it back.

You can also **Remove** a copy that is not finished. Eva asks first and names what you would lose. If a file in the folder changed after you opened the list, Eva stops and asks you to check again. In a terminal, use [`eva work copies`](commands.md#eva-work-and-eva-preset). `eva doctor work-copies` shows the total and warns from 5 GB.

## When Eva restarts or updates

A Work session runs inside Eva's service. When Eva stops, restarts or updates, its open sessions stop too. On macOS and Linux, commands that Codex, Claude Code and Eva Native were running end with it. Nothing is lost:

- The sessions show as **interrupted**. Their history stays.
- Approvals and questions that were waiting are dropped, and the session says how many expired.
- Messages that waited in the queue go **on hold**, as after a [Stop](#what-stop-does). Your next message sends them first. You can also send or remove each one, before you resume too.
- A session with a [Persistent](#persistent) goal resumes by itself.
- Eva Native with project tools goes on with a request that was cut when you press **Resume**. Eva reminds it to check what the last step did, with up to five open tasks and three recent commands recorded for that request.
- To carry on with another one, press **Resume**, or just send a message: Eva starts the tool again in the same folder with the same preset, trust mode and sandbox setting, reopens the tool's own session so it remembers the conversation, and then delivers your message. From the command line: `eva work resume <ID>`, or `eva work send <ID> <TEXT>`. OMP, Codex, Claude Code and Eva Native with project tools can do this.

A session whose tool stopped on its own shows as **failed** with a short reason. When a model reply fails and omp tries again, the session shows a **retry** line instead; it fails only if omp gives up. It can be resumed the same way when the tool supports it. A session you ended stays ended.

## The project sandbox

Each project has a **Sandbox** switch. It is off by default. When it is on, Eva starts that project's Work sessions inside the operating system's sandbox: Bubblewrap (`bwrap`) on Linux, `sandbox-exec` on macOS.

Inside the sandbox the coding tool:

- can change files only in the project folder, in private temporary space, and in its own working folders (for omp, `~/.omp/agent`, where omp keeps its sessions and databases);
- sees the rest of the computer read-only;
- cannot see `~/.ssh`, `~/.aws` and `~/.gnupg`;
- cannot see Eva's own private folders: Eva's data folder (`EVA_HOME`, by default `~/.eva-runtime`, with Eva's sign-in token in `secrets.env`, its database `eva.db` and its control socket `eva.sock`), its older name `~/.eva`, the workbench's folder `~/.workbench-cli` with its key store, and `~/.config/eva-gates`;
- can still use the network, because the models need it. Eva's own web address still needs Eva's sign-in token, which the tool cannot read from `secrets.env`. If you give Eva its token in an environment variable instead (`EVA_API_BEARER_TOKEN`, for example in a container), Eva removes that variable before starting the coding tool.

A session that works in a separate Git work copy (`--worktree`) works in a folder inside Eva's data folder. The sandbox shows that one folder and keeps the rest of Eva's data folder hidden.

The switch counts for every folder inside the project and for its Git work copies, wherever a session is started from. A folder inside it that you added as a project has a switch of its own. An earlier session that you continue keeps its sandbox and never asks less than before.

Turn it on or off in **Work → Project options**, in **Projects**, or from the command line:

```sh
eva project sandbox web-app on
eva project sandbox web-app off
eva project add ~/code/web-app --sandbox
```

If the sandbox is on and this computer cannot provide it (no `bwrap` on Linux, or native Windows), Eva does not start the session at all (`409 sandbox_unavailable`); it never runs it without the sandbox. See [Safety](safety.md#per-project-os-sandbox).

## Limits worth knowing

- **omp's own settings still count, except for what they allow.** omp reads its settings from `~/.omp` and from the project. If they let a tool or command run without asking, Eva adds a settings file for this one session so that omp asks Eva again. What you blocked stays blocked, and your own files are not changed. If Eva cannot read omp's settings, an **Ask for everything** or **Ask for changes** session does not start and says why.
- **omp reads its settings again while it runs.** Eva asks before the agent changes the project's `.omp` folder, in every mode except Turbo. If omp's settings change during a session so that a step could run without asking, Eva stops the session and says so. Resume starts it with the new settings checked. Eva looks after each step, so a step that omp had already started can finish.
- **A search in a folder can show lines from a `.env` file.** In **Ask for everything** and **Ask for changes**, Eva judges the folder a search names, not each file omp finds in it. Searching the file itself asks. Keep passwords and keys out of project folders.
- **In Smart and Turbo, omp approves reading on its own.** Reading and searching files does not reach Eva as a request there, so it never appears as an approval. That includes files outside the project and `.env` files. In **Ask for everything** and **Ask for changes**, omp sends each read to Eva, which allows files in the project and asks about the rest. This is set when the session starts: lowering the level later does not add read requests to a running session.
- **Without the sandbox there is no wall.** The tool runs as your user account and can reach anything your account can. The trust mode decides what asks first; it cannot stop a command once you allowed it.
- **The sandbox makes omp's own settings writable.** omp keeps its settings in the same folder as its sessions, `~/.omp/agent`, so a tool inside the sandbox can change them.
- **A work copy cannot stage or commit inside the sandbox.** Git keeps a work copy's index and history in the project's own `.git` folder, which the sandbox keeps read-only. Commit from outside the session, or work without `--worktree` when the sandbox is on.

## For app builders

Routes, fields and events are in [Newer daemon API routes](api-newer.md).
