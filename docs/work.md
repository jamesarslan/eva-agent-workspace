# Work sessions

A Work session runs on the computer hosting Eva. Eva starts the tool (Oh-My-Pi by default), records the session and shows the requests the tool sends for approval. You can close the browser, open it again on your phone or reattach from a terminal while the session keeps going.

## Chat, Work and Build

Eva has three spaces. They do different jobs.

- **Chat** is everyday conversation, one answer at a time. A chat works in the agent's own folder inside Eva's data folder, unless you put the chat in a [project](projects.md).
- **Work** (`#/work`, `eva work`) is a coding tool that keeps running in a project folder. You talk to it, it reads and changes files and runs commands, and it asks you when it needs you. One project can have several sessions.
- **Build** (`#/factories`) runs repeatable factory runs: a task goes through fixed steps, and checks prove the result before anything is kept.

From a chat, **Open in Work →** opens Work at the chat's project, where you can start a session. The chat itself stays in Chat.

## Check progress

Press **G W** to open Work. **Working** means the agent is busy. **Ready** means it is waiting for input. A project can have several live sessions, even when none is working.

![A project list with requests, a running test and its task preview](images/work.png)

Select **Preview session** at the right of a row. A wide window shows a preview beside the projects. A phone opens it under the row. Select it again to close it. When an agent reports tasks, the preview shows how many are complete and the current task. **Open to resume** takes you to the conversation. The agent waits for you to resume or send a message.

Use **Requests** to open the original question or approval. Filtering by status or typing into **Search work** keeps those requests visible. Expand a project's ended sessions to read past work. The list shows up to 50 sessions with live work first. When older sessions are outside this list, search and counts cover only the displayed set.

While this page is visible, Eva checks session activity every ten seconds. Use **Refresh** to check branches, local changes and project settings again. **Watch factory** also shows supported sessions that started outside Eva.

## Starting a session

You need a [project](projects.md) first: the folder the tool works in.

- **Web interface:** open **Work**. Each project row has a **Start** button. It starts with what you used last time in that project. The arrow next to it opens the full form: the coding tool, the preset, the trust mode, the advisor, and whether to work in a separate Git work copy.
- **Command line:**

  ```sh
  eva work start web-app "Fix the failing date test" --preset fast
  eva work start web-app --trust ask --worktree --attach
  ```

  The project comes first (its name or its `p_…` id), then the first message. Options you leave out come from the project's last session. Other options: `--harness omp|freehand|claude|codex|eva`, `--trust strict|ask|experienced_engineer`, `--advisor` (a second model reviews the work), `--worktree` (work in a separate Git work copy, kept in Eva's data folder) and `--attach` (follow the session in this terminal straight away).

`eva work` on its own shows what needs you, your projects and the open sessions.

### Presets

To keep your coding agent and choose an API account for this session, see
[Use a named account](model-connections.md). Choose **Agent default** to use
the agent's own configuration.

The **Agent** selection controls which models appear. Open the arrow next to **Start** to
change a project's last choice.

- **Eva Native** lists ready model connections from Eva's settings, including OpenRouter Free when configured. The web launcher prefers the active native model for a new project when Eva Native is the Chat engine.
  - **A specific provider** receives just the current message, with no agent tools or conversation history. If that connection fails, Eva reports the problem without trying another provider.
  - **Follow Eva’s model order** lets Eva try the next connection if one fails. A command-line tool can be first or a fallback. It runs with its configured arguments and access. Work trust modes do not restrict what that tool can do on its own. Check the order in Settings before you start.
- **OMP** lists the presets from `modelPresets` in `~/.omp/agent/config.yml`. Change these in OMP. `eva preset list` shows OMP presets, FreeHand connections and sandbox availability.

For project files and plugin tools such as Blender, open the project in **Chat** and
select **Eva Native** there. For persistent coding work, choose a connected coding agent.

## Trust modes

For requests a tool sends to Eva, the trust mode decides which Eva answers for you and which wait for you.

| Trust mode | Runs without asking | Asks you |
|---|---|---|
| **Strict** | Reading and searching files. | Every file change and every command. |
| **Ask** | Reading and searching files, and simple check commands such as `cargo test`, `npm test`, `pytest` and `git status` (one command, nothing chained or redirected). | File changes and every other command. |
| **Experienced engineer** | Normal work inside the project: reading, editing files and running commands. | Steps that cannot be taken back: force-pushing, deleting with `rm -rf` outside the project folder, deploying, `kubectl delete`, `DROP TABLE`, `DROP DATABASE` and `TRUNCATE TABLE`, publishing a package, merging a pull request, sending email or messages, and sending data to another computer with `curl`. |

Steps that cannot be taken back always ask, in every trust mode, even after **Allow in session**.

### Trust modes and the safety level

The computer's [safety level](safety.md#the-safety-level) (`eva level`) caps the trust mode:

- **Safe:** only Strict. New sessions start in Strict.
- **Balanced:** Strict, Ask or Experienced engineer. New sessions start in Experienced engineer.
- **Turbo:** the same three. New sessions start in Experienced engineer.

A project's last choice wins over the starting mode; when the level no longer allows it, the session starts in the highest mode the level allows. Eva reads the level again for every request, so if you lower it while a session runs, the session drops to what the new level allows.

## Approvals and questions

When the tool wants to do something its trust mode does not cover, the session shows **Needs you**.

- In the web interface, the request appears at the top of **Work** and inside the session. **Approve** runs it once. **Approve for this session** covers routine calls to the same tool. For individual file reads, writes and edits, **Allow for this session** covers ordinary files directly in the folder shown. Each tool and folder needs its own approval. Sensitive files, ambiguous requests and irreversible steps still ask. A session approval ends when the live agent stops or another owner contributes to the session. It never changes the computer’s sandbox or the agent’s own permissions. **Deny** refuses the request. You can answer a question with a click or the keyboard. Several questions appear together in a short form.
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
| Stop the current turn. The session stays open. | **Interrupt** (`Esc`) | `eva session stop <ID>` |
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
