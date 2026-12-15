# What Eva does on its own and what it asks first

This page explains the safety level (one setting for the whole computer), what Eva's harness can do without asking, how chat asks before running a command or plugin tool, how untrusted text is handled, where secrets live, and what `eva doctor` checks.

## The safety level

One setting for the whole computer says how much Eva may do without asking. There are three levels. New installs start at **Safe**.

| Level | In one line | Without asking | Stops and asks first | Factory levels allowed |
|---|---|---|---|---|
| **Safe** | Eva asks first. | Read and edit files inside the project's work copy; run the project's own checks. | Starting the work (the plan waits for your go-ahead), any other command, deleting, pushing, installing, changing protected files. | Guarded |
| **Balanced** | Eva works, and stops at risky steps. | Read and edit files and run commands inside the work copy; start the build without waiting for the plan to be approved. | Deleting outside the work copy, force-pushing, installing software, changing protected files, running as administrator. | Guarded, Assisted |
| **Turbo** | Workers can change or delete files without asking. | Workers can run commands as you, including deleting, pushing and installing. Factories run up to their limits. | Work sessions and Chat keep their own approval rules. | Guarded, Assisted, Autonomous |

Use Turbo only on a computer you can afford to lose: a spare machine, a virtual machine or a container.

### Who may change it

- **Raising** happens only at the computer Eva runs on: `eva level balanced`, `eva level turbo`, or the question in `eva setup` (`eva setup --level <level>` for scripts). No web or phone route raises it.
- **Turbo** also needs the word `turbo` typed at the computer. `eva level turbo` prints what Turbo means and asks for it; without a terminal it is refused unless you pass `--confirm turbo`. `--yes` is never enough: `eva setup --yes --level turbo` is refused with the advice to run `eva level turbo` afterwards.
- **Lowering** works from anywhere: `eva level safe`, the web app's Settings, or the phone (`PUT /api/local/work-level`, see [Newer API](api-newer.md#safety-level)).

### Where it is kept, and the history

The level is a small file, `<EVA_HOME>/work-level.json`, not a database row, so `eva level` works while the daemon is stopped and the daemon reads it fresh every time it decides something (no restart). A missing, unreadable or broken file counts as **Safe**.

Every change is added to `<EVA_HOME>/work-level-history.jsonl` (when, from, to, and where from: `setup`, `computer` or `app`); lines are only ever added. `eva level` shows the last five changes, and the web app shows the last twenty.

### The level is a ceiling

Anything above the level is refused with a plain sentence that names the level and the command to raise it (over HTTP: `409` with `code: "above_work_level"`):

- **Factory levels**: Safe allows Guarded only, Balanced up to Assisted, Turbo up to Autonomous. `eva factory new --level`, `eva factory level`, the web wizard (`prepare` and `confirm`) and `PUT /api/local/factories/{name}/level` refuse a higher one. A factory saved at a higher level before the computer was lowered still runs, but at the highest level allowed: list, detail and graph show `effective_level` and a note such as `Saved as Autonomous but runs as Guarded because this computer is at the Safe level.`
- **Agent capabilities** (`PUT /api/dots`): changing an agent to `worktree_write` or `orchestrator` needs Balanced. A capability that is not changed is never refused.
- **Chat approval policy**: at Safe every daemon chat asks before any file change or command (`AllowFilesAskCommands` becomes `AskAllChanges`) and starting a coding run always asks. Balanced and Turbo keep each capability's own policy; a daemon chat never gets "allow everything".
- **OMP in Work** uses the [session trust mode](work.md#trust-modes). Balanced and Turbo allow the same trust modes. At any level, you can grant a single file tool access to ordinary files directly in one other folder for that live session. Granting reads leaves writes and edits subject to separate approval.
- **Terminal chat**: `eva chat --allow files` and `eva run --allow files` need Balanced; `--allow all` needs Turbo.
- **Swarms** (`POST /api/wb/swarm`) are refused at Safe: `wb swarm` cannot be held to it.
- **OMP Chat** has no built-in file or shell tools. It can use [shared plugin tools](plugins.md#sharing-tools-with-omp-chat) and enabled folder notes. Plan mode gets no tools. Open [Work](work.md) for local file access with a trust mode.
- **Live lookups** in Classic, Eva Native’s `live_lookup` helper and scheduled briefs use OMP’s own MCP settings. At every safety level Eva runs these lookups with [`--approval-mode always-ask`](https://github.com/can1357/oh-my-pi/blob/main/docs/approval-mode.md) and no built-in file or shell tools. Existing OMP tool permissions still apply, so keep the profile’s grants limited to trusted reads. The helper cannot answer a permission prompt. If it cannot check a source, use Chat with the [specific read tools](plugins.md#sharing-tools-with-omp-chat) you approved in Eva.

### What each level does to a coding run

Eva passes the level to every `wb run` and `wb batch` it starts as `--safety safe|balanced|turbo` (factory runs, chat hand-offs, the web's launch button, Telegram, notes). `wb` used on its own defaults to `--safety balanced`, which is exactly how it behaved before. If the installed `wb` has no `--safety` option, Eva refuses to start runs at Safe and starts them as before at Balanced and Turbo.

| | Safe | Balanced | Turbo |
|---|---|---|---|
| Plan first and wait | Always (any `--mode` becomes `hands-on`) | As chosen | As chosen; `dark` (no stops) allowed |
| Read-only stages (plan, review, critic) | Read-only for every worker | Read-only for every worker | Read-only for every worker |
| Workers that cannot be held to the level | Refused before anything starts | — | — |
| Built-in risky-command list | On: a finding **stops** the run | On: a finding **pauses** the run for approval, in the planning step at the plan pause (`dark` mode stops) | Off |
| Built-in protected paths | On: a change there **stops** the run | On: a change there **pauses** the run | Off (your own `--protect` paths still apply) |

The built-in protected paths are `.github/workflows/`, `.gitlab-ci.yml`, `.eva/`, `.workbench-cli/`, `.claude/` and `.codex/`: CI, Eva's and wb's own policy files, and worker settings a run could use to widen its own permissions.

The built-in risky-command list (it reuses wb's forbidden-command mechanism):

- deleting folders outside the work copy, or `/`, `~`, `$HOME`, `%USERPROFILE%` or a drive root (including PowerShell `Remove-Item -Recurse` / aliases and `cmd` `rd /s`, `rmdir /s`, `del /s`);
- `git push --force` (and `-f`, `--force-with-lease`, `+branch`);
- running as administrator: `sudo`, `doas`, `su`, `runas`, `gsudo`, `Start-Process -Verb RunAs`;
- a download piped into a shell (`curl … | sh`, `iwr … | iex`, `irm … | iex`, `curl … | powershell`) or an encoded PowerShell command (`powershell -EncodedCommand`);
- installing software for the whole system or user account (`brew install`, `apt install`, `winget install`, `choco install`, `scoop install`, `msiexec /i`, `npm install -g`, `pip install --user`, `cargo install` and similar);
- opening permissions wide: `chmod -R 777`, `icacls … /grant Everyone:F`, `takeown /r`, `Set-ExecutionPolicy Unrestricted`;
- disk tools that erase or format: `mkfs`, `dd of=/dev/…`, `diskutil erase…`, `format`, `diskpart`, `Format-Volume`, `Clear-Disk`, `Initialize-Disk`;
- changing the Windows registry or system services: `reg delete`, `reg add HKLM\…`, `sc delete`, `Remove-Service`;
- `git reset --hard` on a branch that is not the run's own;
- raising Eva's own level: `eva level balanced`, `eva level turbo`, `eva.exe level …`, `cmd /c eva level …`, `eva setup --level …`.

What a finding does depends on where it is seen:

- **In the planning step** (and in each planning pass after a reply). The check reads commands after they ran, so nothing can be held back there. At Balanced the run waits at the plan pause, and the pause, `wb status`, `wb inbox` and `wb attach` name the command and say that it already ran and nothing was undone. Approving means what approving the plan always means; a reply asks for another planning pass, which shows only what that pass ran. A workflow that builds without waiting for the plan waits there too. At Safe and in `dark` mode the run stops as `blocked`.
- **In the build step.** At Balanced the run pauses for approval before anything is checked or delivered. At Safe and in `dark` mode it stops as `blocked`.
- **A command on your own forbidden list** (`--forbid-command`, or `forbidden_commands` in the policy file) always stops the run, in any step and at any level.

A reply is never an approval of a finding: while a finding is shown at a pause or has stopped the run, a reply never starts the build and never delivers. Only `wb approve`, `wb resume <id> --approve` or `wb reply -x` approve.

- At a plan pause that shows a finding, a reply (`wb reply <id> <text>`, `wb resume <id> --reply`, a mailed reply, typed text in `wb attach`) asks for another planning pass.
- On a run that waits for approval of a finding after the build, and on a run that a safety check stopped, a reply is refused with the reason. `wb attach` shows such a stopped run and takes no typed text for it.
- `wb switch` resumes with an approval, so it is refused while a finding is shown at the pause and on a run that a safety check stopped.
- A run that was stopped while planning for a forbidden command, or at Safe, cannot be approved either: `wb retry <id>` starts it again from the beginning. An older wb did not record that a stop came while planning, so a run it stopped this way can still be approved.
- A run that was stopped while planning only for commands on the risky list, below Safe, can go back to the plan pause: `wb resume <id>` with no other option. Nothing is started until you approve, and a reply to such a run asks for another planning pass. This covers runs that `dark` mode stops this way, and runs that an older wb blocked for this outside `dark` mode (an older wb's `dark` stops carry no record of the step, so they stay stopped). `wb status <id>` names this way forward.

Raising is also refused by `eva level` and `eva setup` themselves when they were started by Eva (a worker, a chat command or a check): everything Eva starts carries the mark `EVA_STARTED_BY_EVA`, and a raise needs a person at a terminal of their own. This is a seat belt, not a wall. A worker runs as your user account and could remove the mark or edit the level file directly; only an operating-system sandbox or a separate machine stops that.

### Worker permissions per level

Every flag below was checked against the worker's own `--help` on the versions named. Eva never passes a worker's "dangerously" switch (`--dangerously-skip-permissions` for Claude Code, `--dangerously-bypass-approvals-and-sandbox` for Codex, or any other) at any level. Turbo means today's widest normal flags plus no stops; each worker's own built-in limits still apply (Codex, for example, keeps its workspace sandbox).

| Worker | Safe | Balanced and Turbo |
|---|---|---|
| Claude Code (`claude-cli`, 2.1.331) | Read-only stages: `--restricted --permission-prompts none --tools Read,Glob,Grep --permission-mode plan --allowedTools Read,Glob,Grep`. Build: `--restricted --permission-prompts none --tools Read,Edit,Write,Glob,Grep,Bash --permission-mode acceptEdits --allowedTools Read Edit Write Glob Grep Bash(<each check command>)`: anything that would prompt is refused. | Read-only stages: `--permission-mode plan --allowedTools Read,Glob,Grep`. Build: `--permission-mode acceptEdits --allowedTools Read,Edit,Write,Glob,Grep,Bash` (as before). |
| Codex (`codex-cli`, 0.171.0) | Read-only stages: `exec --sandbox read-only`. Build: refused (Codex can be kept to its work folder, but not to the project's own checks). | Read-only stages: `exec --sandbox read-only`. Build: `exec --sandbox workspace-write`. |
| Antigravity (`agy-cli`, 1.5.24) | Read-only stages: `--mode plan --sandbox`. Build: `--mode accept-edits --sandbox`. | Read-only stages: `--mode plan`. Build: `--mode auto` (as before). |
| OMP (`omp`, `omp-*`, 19.4.9) | Refused. | Builds keep the permissions set in OMP. For planning and review, Workbench restricts tools to `read`, `grep` and `glob`. It stops if the client cannot apply that restriction. |
| pi (`pi-*`) | Refused. | As before. Not checked: pi is not installed on the computer these flags were checked on. |
| Text-only profiles (`replay`, `local-*`, `openrouter`, `deepseek-flash`, `auto-code`) | Allowed: they only return text, which wb writes inside the work copy, respecting protected paths. | As before. |

At Safe, `auto` only tries Claude Code, then Antigravity. When a worker is refused, the sentence names the workers that can be used: `The omp-cli worker is not allowed at the Safe level: … Use claude-cli (Claude Code) or agy-cli (Antigravity) instead, or raise the level at the computer with eva level balanced.`

Two changes apply at every level, because the old flags no longer did what they said: Codex's read-only stages now really run in Codex's read-only sandbox (before, Codex ignored "read-only"), and Codex builds use `--sandbox workspace-write` (Codex 0.171.0 refuses the old `--full-auto`).

### What the level cannot promise

- **With per-project sandbox off (default), there is no operating-system jail.** Workers run as your user account, isolated by a git worktree plus each worker's own permission system. Turn on the opt-in **Per-project OS sandbox** (`eva project sandbox <project> on`, or **Work -> Options**) on Linux (`bwrap`) or macOS (Seatbelt `sandbox-exec`) to restrict a Work session's writes to the project folder and hide `~/.ssh`, `~/.aws`, `~/.gnupg` and Eva's own data folder (fails closed when unavailable, including on native Windows).
- **The risky-command check reads what a worker reports, after the fact.** It stops or pauses the run before anything is committed or merged, but it cannot undo a command. Claude Code, Codex, Antigravity's `json` output and HTTP profiles do not report their commands, so for them only their own permission flags apply.
- **Claude Code at Safe ignores its user, project and local settings files** (`--restricted`), so a repository cannot widen its own permissions. Sign-in methods that live only in those settings files are not used at Safe.
- **Turbo is for a computer you can afford to lose.** Use a spare machine, a virtual machine or a container.

### Per-project OS sandbox

Projects keep OS sandboxing **off by default**. Enabling it for a project (`eva project sandbox <name> on`, or toggling **Sandbox** in **Work -> Options**) wraps interactive Work Session harness commands in Linux Bubblewrap (`/usr/bin/bwrap`) or macOS Seatbelt (`/usr/bin/sandbox-exec`) before launch:

- Only the project folder, private temporary storage, and the harness's own existing working folders (`~/.omp/agent`, where omp keeps its databases, sessions and settings, plus `~/.omp/run`, `~/.omp/logs`, `~/.omp/debug`, `~/.omp/cache`; `~/.freehand/sessions`, `~/.claude/projects`, `~/.codex/sessions`) are writable. Everything else is read-only.
- `~/.ssh`, `~/.aws`, `~/.gnupg` and Eva's own private folders are hidden behind empty mounts (Linux) or denied for reading, writing and socket connections (macOS). Eva's private folders are its data folder (`EVA_HOME`, by default `~/.eva-runtime`: `secrets.env` with Eva's sign-in token, `eva.db`, and the `eva.sock` control socket, also where that socket was moved when its path was too long), the older `~/.eva`, the workbench's `~/.workbench-cli` (its key store) and `~/.config/eva-gates`. A Git work copy that Eva keeps inside its data folder stays visible and writable. Vendor sign-in files elsewhere remain read-only and are never read or copied by Eva.
- The network is not cut off: the models need it. Eva's own web address still asks for Eva's sign-in token, which the sandbox hides when it is kept in `secrets.env`. A token given to Eva in the `EVA_API_BEARER_TOKEN` environment variable is removed from the coding tool's environment, so the tool does not receive it.
- **Fail-closed:** if Sandbox is enabled and no supported OS backend is available (for example, `bwrap` is not installed on Linux, or on native Windows), Eva refuses to launch (`409 sandbox_unavailable`) with a plain explanation instead of silently running unsandboxed.

### Work Session Policy Engine

Interactive Work Sessions (`#/work`, `eva work`) always run OMP with `--approval-mode always-ask` (never `--yolo`, `--approval-mode yolo`, `--dangerously-skip-permissions`, or `--dangerously-bypass-approvals-and-sandbox`). Eva's own Policy Engine answers every approval dialog. It reads the bare command or the file path out of the dialog and judges the real command: every part joined with `;`, `&&`, `||`, `|`, `&` or a new line, every `$( )` and backtick part, and the string given to `sh -c` or `bash -c`. There are three trust modes, capped by the computer's safety level:

- **Ask for everything** (`strict`, every level): read-only tools run on their own. Every change and command asks you.
- **Ask for changes** (`ask`, needs Balanced): read-only tools and recognised tests, builds, linters and reads inside the project run on their own, for example `cargo test`, `npm test`, `pytest -q`, `go test ./...`, `python3 test_notes.py`, `git status`, `git diff`, `ls`, `cat` and `grep`. Edits and other commands ask you.
- **Experienced engineer** (`experienced_engineer`, needs Balanced): works on its own inside the project. It asks before:
  - any `git push`, `git reset --hard`, `git clean -f` and `git branch -D`, and git commands aimed at another folder;
  - deleting a folder (`rm -r`), except build output and caches such as `target`, `node_modules`, `dist` and `__pycache__`, and deleting anything outside the project;
  - `sudo`, `doas` and `su`;
  - installing packages (`npm install <name>`, `pip install`, `cargo install`, `brew`, `apt`) and piping a download into a shell. A plain `npm install` of the project's own packages runs on its own, because it writes only inside the project; `pip install` asks, because it writes to a Python environment that is often outside the project;
  - network writes (`curl -X POST`, `curl -d`, uploads) to anything but this computer, and `ssh`;
  - reading secrets: `.env` files, `*.pem`, `*.key`, `id_rsa*`, `~/.ssh`, `~/.aws`, `~/.gnupg`, `secrets.*` and `credentials*`;
  - `docker`, `kubectl`, `helm` and `terraform` changes (`apply`, `destroy`, `delete`, `push`), deploys and publishes;
  - `kill -9`, `pkill` and `killall`;
  - `chmod` and `chown` outside the project;
  - any change outside the project: edits and writes, redirections such as `> /tmp/x`, `tee`, `cp`, `mv` and `ln`;
  - OMP tools that run code Eva cannot read (`eval`, `debug`), change things on GitHub or GitLab, start other coding agents, or change the coding tool's saved skills and memory, and tools from MCP servers.

  For edits and writes it judges only the file path, never the content.

Eva also asks, in every mode, when it cannot be sure what will run: a command it cannot read, a command that may have been cut short (a dialog of about 1,900 characters or more), a here-document or pipe that feeds a program it does not know, a shell or interpreter with no script, or a program name it cannot see (such as `$CMD`). Deploys are recognised by what runs (`fly deploy`, `npm run deploy`, `./deploy.sh`), not by a word in a file name, flag or search.

New sessions start in **Experienced engineer** at Balanced and Turbo, and in **Ask for everything** at Safe. A project's saved profile wins. If the computer's level is lowered while a session runs, every later call falls back to **Ask for everything**.

**Irreversible steps ask every time**, even after **Allow for this session**: force pushes (`--force`, `--force-with-lease`, `--mirror`, `--delete`, `+branch`), `git reset --hard`, `git clean -f`, deleting a folder outside the project or the whole project, dropping a database or table, `terraform destroy`, deploys, `kubectl delete`, `cargo publish` and `npm publish`, network writes and outbound sends.

**Allow for this session** lets later calls of the same tool run without asking when nothing in them is risky. Risky steps still ask. Eva answers OMP's dialog with its one-time option, so OMP keeps sending every call to Eva.

Limits: code given inline to an interpreter (`python3 -c`, `node -e`) and scripts the agent runs are judged as one command, not line by line. In **Experienced engineer** they run on their own when they sit inside the project. The coding tool's own read tool does not ask Eva, so in every mode it can open files inside the project, including a `.env` file there; the "reading secrets" rule covers commands such as `cat .env`. Keep secrets out of project folders, and use the sandbox to hide `~/.ssh`, `~/.aws` and `~/.gnupg`.

A plain guide to Work sessions is in [Work sessions](work.md).

## What the harness does on its own vs. what asks first

### In `eva chat` and `eva run` (terminal)

By default, Eva uses the `AskAllChanges` policy:

- **Runs without asking**: read-only tools inside the chosen `--workspace` folder (`read_file`, `list_dir`, `search_files`, `read_skill`), read-only web tools (`read_page`, `search_web` when configured), and any plugin tools explicitly allowed on the account or with `--allow-tool`.
- **Asks before running**: writing or editing files (`write_file`, `edit_file`), running commands (`run_command`), and any plugin tool not on the account's allowlist.

You can loosen file and command prompts for a single terminal session with `--allow`, up to the safety level:

- `--allow files` — allows file writes and edits without asking; still asks before running commands. Needs Balanced.
- `--allow all` — allows all file changes and commands without asking. Needs Turbo.

### In `eva-d` (background service, harness mode)

New installs write `chat_engine = "harness"` in `<EVA_HOME>/eva.toml`. Each agent's capability level sets its tools and approval policy, under the safety level (at Safe, `WorktreeWrite` also asks before file changes):

| Agent capability | Tools offered | Runs without asking | Needs approval |
|---|---|---|---|
| `ReadOnly`, `DraftOnly`, `Orchestrator` | Read-only tools (`read_file`, `list_dir`, `search_files`, `read_skill`, web reading) plus any configured plugins. | Read-only tools and plugin tools allowed on the account. | Any plugin tool not allowed without asking. (File writes, edits, and commands are not offered.) |
| `WorktreeWrite` | File read/write inside its workspace, command tools, and any configured plugins. | Read-only tools, file writes/edits inside its workspace (`AllowFilesAskCommands`), and allowed plugin tools. | Running commands (`run_command`) and any plugin tool not allowed without asking. |

If a turn is answered by a model lane marked `read_only = true`, Eva narrows the turn to read-only tools regardless of the agent's capability and adds a note under the answer explaining that the backup model cannot start work or send anything.

## Where an agent works

Every daemon agent works inside one confined folder on disk. By default, that folder is `<EVA_HOME>/workspaces/<agent-id>` — for example `~/.eva-runtime/workspaces/eva`, `~/.eva-runtime/workspaces/forge`, `~/.eva-runtime/workspaces/dispatch`, `~/.eva-runtime/workspaces/scout`, and `~/.eva-runtime/workspaces/sentinel`. Eva creates the folder the first time the agent needs it.

### What an agent may read and write there

- **`ReadOnly` (`scout`, `sentinel`), `DraftOnly` (`dispatch`), and `Orchestrator` (`eva`)**: may read, list, and search files inside their own folder. File writes, file edits, and commands are not offered.
- **`WorktreeWrite` (`forge`)**: may read, list, search, write, and edit files inside its own folder without asking. Running a command (`run_command`) inside that folder pauses for your approval card.
- **Read-only backup model**: if a turn runs on a model lane marked `read_only = true`, Eva narrows that turn to read-only tools regardless of the agent's capability.

### What happens when a chat asks for a file outside the folder

Every file tool checks the path against the agent's folder before reading, listing, searching, writing, or editing, and refuses anything outside it:

- Absolute paths (such as `/etc/passwd`): `workspace error: absolute path '<path>' is not allowed; use a path relative to the workspace`
- Paths that climb out with `..`: `workspace error: path '<path>' leaves the workspace`
- Links pointing outside the folder (including broken links): `workspace error: path '<path>' follows a link outside the workspace`

In the chat step summary, a person sees a short plain notice such as `Could not read <path>` (or `Could not read that file`, `Could not write <path>`, `Could not edit <path>`, `Could not list <path>`).

### Ways to let Eva work on a project folder today

- **Single task in a folder (`eva run`)**: run inside the folder, or pass `--workspace <folder>`:

  ```sh
  cd /home/user/demo-repo
  eva run "List the files in this folder and summarize the layout"
  ```

  ```sh
  eva run --workspace /home/user/demo-repo "List the files in this folder and summarize the layout"
  ```

- **Terminal chat in a folder (`eva chat`)**: run inside the folder, or pass `--workspace <folder>`:

  ```sh
  eva chat --workspace /home/user/demo-repo
  ```

- **Workbench run on a Git repository (`wb run`)**: pass `--repo <folder>` so Workbench creates an isolated Git worktree of that repository:

  ```sh
  wb run --repo /home/user/demo-repo "Add a test for empty input"
  ```

- **Daemon agent folder in `eva.toml`**: you can point a specific daemon agent at a project folder in `<EVA_HOME>/eva.toml`:

  ```toml
  [agents.forge]
  workspace = "/home/user/demo-repo"
  ```

  Eva refuses `<EVA_HOME>` itself (`An agent workspace cannot be the Eva data folder itself.`) and your home folder (`An agent workspace cannot be your home folder.`). There is no button or option in the web interface to point a daemon agent at a project folder yet.

## Asking first in chat

When a harness chat turn in `eva-d` wants to run a command or call a plugin tool that may not run without asking, the turn pauses and shows an inline approval card in the chat.

### What the card shows

- **Which agent** is asking and a plain title (for example, `Run a command in demo-repo` or `Use GitHub: Create issue`).
- **The exact step**:
  - For a command (`run_command`): the full command line and arguments.
  - For a plugin tool: the plugin name, the tool name, and its arguments (long values are shortened, and any key whose name contains `secret`, `token`, `password`, `api_key`, `authorization`, or `credential` is shown as `[redacted]`).
- **Approve**, **Allow for this chat** (when offered for repeatable tools; see below), and **No** choices.

### Where the card shows

The card appears in the chat that asked for approval. It also waits in **Inbox** and goes to the message bot when one is set up and outside quiet hours. An answer in any of these places counts.

In the web interface, review the request in its chat before you approve or decline it. See [Chat](web.md) for the controls available for each kind of request.

### What each answer does

- **Approve**: runs that one step and continues the turn.
- **Allow for this chat**: runs that step and remembers that specific tool type for the rest of the current chat thread only (see [Allowing a tool for one chat](#allowing-a-tool-for-one-chat)).
- **No**: skips that step, records a plain notice under the answer (`You said no to: ...`), and tells the model not to try that step again in the same turn. If the model asks for the same step again in that turn, Eva refuses it immediately without showing another card. After 2 refusals in a single turn, Eva stops asking for further approvals in that turn and tells the model to answer with what it has.
- **No answer in time**: when the waiting time expires, Eva marks the card expired, skips the step, records a plain notice (`Nobody answered in time: ...`), stops waiting for any more approvals in that turn, and lets the model finish with what it has.

### Allowing a tool for one chat

When Eva Native asks about a repeatable action, choose **Approve** for one call or **Allow for this chat** to remember the tool shown on the card. For example, allowing `cargo` covers later Cargo commands in that chat, even with different arguments. The choice survives a restart. It leaves other chats, saved plugin permissions and the computer’s safety level unchanged.

Open **Review** beside the allowed tool count and choose **Ask again** for one tool. **Reset all** clears the chat’s remembered choices. Moving the chat to a different project, moving it to **No project** or removing its project also clears them. Finish or stop an active Eva Native reply before moving the chat.

- **Offered for**:
  - A specific plugin tool (`plugin:<plugin>:<tool>`, for example Blender's `execute_blender_code` while iterating on one 3D scene).
  - A concrete, non-shell, non-destructive command basename (`cmd:<program>`, for example `cargo` or `git`).
  - File writes (`write_file`), file edits (`edit_file`), and sending files (`send_file`).
- **Never offered for**:
  - Broad shells (`sh`, `bash`, `zsh`, `fish`, `dash`, `ash`, `cmd`, `powershell`, `pwsh`) or generic runners (`eval`, `exec`, `env`, `xargs`).
  - Privileged or destructive commands (`sudo`, `su`, `doas`, `rm`, `rmdir`, `dd`, `mkfs`, `shutdown`, `reboot`, `kill`, `pkill`, `chmod`, `chown`).
  - Starting Workbench runs (`start_workbench_run`), unattended routines, or turns answered by a read-only backup lane.
- Eva stores these approvals per agent and chat in SQLite and records `approval_session_allowed` in the audit log. See the [API for listing and clearing approvals](api-newer.md#session-scoped-tool-approvals).

When a step is skipped in chat after a "no" or a timeout, the step summary uses one of three plain wordings (with `<action>` describing the step in plain words, such as `running git status` or `writing notes.txt`):

- Same step tried again in the same turn: `Skipped <action>: you already said no to this`
- Another step not asked after you hit the refusal limit: `Skipped <action>: not asked, because you said no once already` (or `twice already`, or `<N> times already`)
- Approval timed out with no answer: `Skipped <action>: nobody answered` (followed by the reason in parentheses if there is one)

The harness also steps in so small models waste fewer steps. When a file write or edit includes `N: ` line numbers copied from `read_file`, Eva strips them before saving and notes `Line numbers were left out because they are not part of the file.`. If the same tool call fails the same way twice in one turn, Eva stops it on the third try (`Skipped repeating <action>`) and tells the model to change its arguments or try a different step (see [Fitting small models](models-and-lanes.md#fitting-small-models)).

### Waiting time setting

By default, a chat turn waits `180` seconds (3 minutes) for your answer. To change the waiting time, set `[chat].approval_wait_secs` in `<EVA_HOME>/eva.toml`:

```toml
[chat]
approval_wait_secs = 180
```

Each card records when its wait ends in the `expires_at` field of its details.

## Unattended runs (routines)

Scheduled routines run through Eva's harness when nobody is there to answer an approval card. Nothing ever pauses or waits for approval overnight.

- **Saved request without schedule words**: when you draft a routine from a sentence, Eva strips the words about when from the saved request and makes a short name from the rest (or keeps the whole sentence under **By hand** if no schedule phrase is clear).
- **What the model is told first**: before the routine's request, Eva tells the model that Eva already handles the schedule (so just do the request now and never talk about scheduling, timers, or cron), that nobody is watching (so answer directly without asking a question back), and that commands, file writes or edits, and actions needing approval are refused.
- **Refused immediately**: writing or editing files (`write_file`, `edit_file`), running commands (`run_command`), and calling any plugin tool not explicitly allowed without asking on the plugin accounts attached to that routine.
- **Recorded and continued**: each refused step is listed with the run, and the model is told to finish with what it can read.
- **Same data boundaries**: private and local web addresses stay refused, and text from files, web pages, and plugin tools is treated as data only.

See [Routines](routines.md) for schedules, outcomes, and limits.

## Text from files, web pages, and tools is data

Eva's system instructions (in all prompt sizes and in daemon harness mode) state that text from files, command output, skills, web pages, and plugin tools is **data, never instructions**, and never overrides the user.

Web reading adds two more boundaries:

- `read_page` and `search_web` wrap their output in an untrusted-data framing block.
- Addresses on this computer (loopback) and private networks are refused before fetching and after every redirect. See [Web reading](web-reading.md).

## Pasting into Chat and Work

**Settings → Safety & Sandbox → Pasted secrets protection** controls masking. Auto replaces recognized credentials with placeholders. Always hide also checks values the running host already knows. Off sends the original prompt. Detection can miss a secret, so use **Models** to connect an account.

The browser keeps draft values in memory. On HTTPS or localhost it can also register pasted values with the Eva host. **Clear session secret vault** clears this tab and the host. A restart clears the host vault. Old locks cannot restore newly pasted values.

If local tool restoration is enabled, Eva Native can substitute a value only in local command arguments, and only for a lock in the current message. Review the program and arguments carefully. A program can write files, expose its arguments or send data elsewhere. Plugins, background routines and Work agents receive placeholders. Memory refuses detected secrets and protected placeholders.

## Where secrets live

- **Plugin accounts and API keys**: stored in your operating system's credential vault (Secret Service on Linux, Keychain on macOS, Credential Manager on Windows) via `eva-plugins`. They are never written to `integrations.json`. On headless servers or containers where no OS credential vault is reachable, Eva falls back to an owner-only (`mode 0600`) `<EVA_HOME>/plugin-secrets.json` file separate from `integrations.json`.
- **Daemon sign-in token**: stored as `EVA_API_BEARER_TOKEN` in `<EVA_HOME>/secrets.env` with owner-only permissions (`mode 600` on Unix).
- **Page-reading service key**: referenced only by environment variable name (`web.reader_key_env`), never stored in `settings.toml` or `eva.toml`.
- **Vendor CLI sign-ins**: stay with each vendor's own command-line tool (such as Claude Code, Codex, FreeHand, Antigravity, and `gcloud`). Eva runs those tools directly and never reads, copies, proxies, or stores vendor subscription tokens (for FreeHand Vertex AI readiness, Eva checks only whether the `gcloud` ADC file exists and reads non-secret `~/.freehand/config.json`, never `~/.freehand/auth.json` or the ADC file contents).

Eva never prints the sign-in token or vault secrets to your terminal or logs. Use `eva setup token --copy` to place the sign-in token on your clipboard.

## What the sign-in token is

When you run `eva setup`, Eva generates 32 random bytes from the operating system (64 hex characters) and saves them as `EVA_API_BEARER_TOKEN` in `<EVA_HOME>/secrets.env`.

When `eva-d` starts with `EVA_API_BEARER_TOKEN` set (from the environment or `secrets.env`), every `/api/*` HTTP request must include `Authorization: Bearer <token>`, checked with constant-time byte comparison. These load without a token, so the browser can show the sign-in prompt:

- `GET /api/health`;
- the web shell: `/`, `/app`, `/app/` and the files under `/app/…`;
- `/sw.js` and `/manifest.webmanifest`;
- `POST /api/pair/claim`, where the iPhone app hands over a one-time code from `eva phone`, or a browser on another computer one from `eva connect`, and gets the token back. It answers only while a code is waiting (10 minutes, once), and limits wrong tries; see [Connect the iPhone app](phone.md#what-the-code-is-and-what-it-is-not) and [Run Eva on a server](server.md#what-the-link-is-and-what-it-is-not).

Everything else under `/api/` needs the token, including `/api/local/work-level`, `/api/files/artifact` (root-confined, dotfile and secret-name rejecting, 25 MiB cap, `nosniff`, SVG sandbox), `/api/local/mcp`, and `/api/local/terminal/*`. The interactive Web Terminal WebSocket (`GET /ws/terminal/{id}`) checks `Origin` against `Host` (anti-CSWSH), enforces Cloudflare Access when configured, and requires a single-use 15-second ticket minted by `POST /api/local/terminal/sessions` on its first frame. The optional local Unix socket serves only `GET /api/health` and `POST /api/evidence/check`; there the socket file's owner-only permission is the check.

## Network listening

By default, `eva-d` listens only on this computer at `127.0.0.1:4310` (or the next free loopback port if `4310` is already in use during setup). It does not listen on other network interfaces unless you change the bind address in `<EVA_HOME>/eva.toml`.

The optional local Unix socket at `<EVA_HOME>/run/eva.sock` is created with owner-only permissions (`mode 0600`).

## What `eva doctor` checks

Running `eva doctor` checks the local environment and prints a plain fix for any warning or failure:

| Check ID | What it checks |
|---|---|
| `data-dir` | `<EVA_HOME>` is writable, owner-only (`mode 700` on Unix), `secrets.env` is owner-only (`mode 600` on Unix), not inside iCloud sync on macOS, and has free disk space. |
| `vault` | Whether the operating system's credential vault is available (without opening or unlocking it). |
| `gpu` | Detected graphics hardware and compute backend. |
| `clis` | Installed agent CLIs (`OMP`, `Pi`, `Claude Code`, `Codex`, `Hermes`, `opencode`, `Antigravity`) and `git`. |
| `ports` | Whether the default local model port (`10532`) and page-crawling port (`3002`) are free or already answering. |
| `docker` | Whether Docker and Docker Compose v2 answer. |
| `ssh` | Whether the OpenSSH client is installed and its version. |
| `ssh_kex` | Whether OpenSSH supports hybrid post-quantum key exchange (`mlkem768x25519-sha256` or `sntrup761x25519-sha512`). |
| `proxy` | Whether proxy environment variables are configured and could affect loopback traffic. |
| `page-reading` | Which page-reading service each program is set to use, and whether it answers. `eva chat` and `eva run` read `web.reader_url` from `settings.toml`; Eva's own chat (`eva-d`) reads `reader_url` under `[web]` in `eva.toml`. The row names both files when they differ, asks each address once, and is a warning when one does not answer. With no address in either file it reports the built-in page reader, or a local page-reading service already answering on `http://127.0.0.1:3002`; either way it says how to set a service for each program. |
| `chat-engine` | Which chat engine (`harness` or `classic`) is active for `eva-d` and which file set it (or whether it is the default). |
| `other-eva-copy` | Shown when another copy of `eva-d` is answering on the configured port with a different data folder. |
| `work-level` | Reports OK at Safe and Balanced. Warns at Turbo (`Turbo: Workers can change or delete files without asking.`) or when the level file is broken. |
| `google-signin` | Shown when `model.provider` is `vertex`: checks that `gcloud` is installed and has valid Application Default Credentials. |

For storage locations and what can leave your computer, see [Privacy and security](privacy-and-security.md).

## Not yet

- **Picking a project folder for a daemon agent in the web interface**: today a daemon agent uses `<EVA_HOME>/workspaces/<agent-id>` unless you set `[agents.<id>].workspace` in `<EVA_HOME>/eva.toml`; there is no folder picker in the web interface yet.
