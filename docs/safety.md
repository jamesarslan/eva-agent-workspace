# What Eva does on its own and what it asks first

This page explains the safety level (one setting for the whole computer), what Eva's harness can do without asking, how chat asks before running a command or plugin tool, how untrusted text is handled, where secrets live, and what `eva doctor` checks.

## The safety level

One setting for the whole computer says how much Eva may do without asking. There are three levels. A new install starts at **Balanced**, where Eva starts in [Smart](#smart-and-its-judge) with or without a second model. An Eva that was used before keeps the level that its owner chose, or **Safe** when nobody chose one. An agent that runs `eva setup` gets Safe. So does a server where `eva-d` starts without a first start or `eva setup` by a person.

| Level | In one line | Without asking | Stops and asks first | Factory levels allowed |
|---|---|---|---|---|
| **Safe** | Eva asks first. | Read and edit files inside the project's work copy; run the project's own checks. | Starting the work (the plan waits for your go-ahead), any other command, deleting, pushing, installing, changing protected files. | Guarded |
| **Balanced** | Eva works, and stops at risky steps. | Read and edit files and run commands inside the work copy; start the build without waiting for the plan to be approved. | Deleting outside the work copy, force-pushing, installing software, changing protected files, running as administrator. | Guarded, Assisted |
| **Turbo** | Workers can change or delete files without asking. | Workers can run commands as you, including deleting, pushing and installing. Factories run up to their limits. | Work sessions and Chat keep their own approval rules. | Guarded, Assisted, Autonomous |

Use Turbo only on a computer you can afford to lose: a spare machine, a virtual machine or a container.

### Who may change it

- **Raising** happens only at the computer Eva runs on: `eva level balanced`, `eva level turbo`, or the question in `eva setup` (`eva setup --level <level>` for scripts). No web or phone route raises it.
- **Turbo** also needs the word `turbo` typed at the computer. `eva level turbo` prints what Turbo means and asks for it; without a terminal it is refused unless you pass `--confirm turbo`. A script that nobody holds any more, started with `setsid` for example, cannot raise the level unless the running Eva sees that no agent started it. `--yes` is never enough: `eva setup --yes --level turbo` is refused with the advice to run `eva level turbo` afterwards.
- **Lowering** works from anywhere: `eva level safe`, the web app's Settings, or the phone (`PUT /api/local/work-level`, see [Newer API](api-newer.md#safety-level)).

### Where it is kept, and the history

The level is a small file, `<EVA_HOME>/work-level.json`, not a database row, so `eva level` works while the daemon is stopped and the daemon reads it fresh every time it decides something (no restart). A missing, unreadable or broken file counts as **Safe**: the start at Balanced is written into this file when Eva makes her data folder, by `eva setup`, the first start of `eva` in a folder, or the Mac app.

Every change is added to `<EVA_HOME>/work-level-history.jsonl` (when, from, to, and where from: `setup`, `computer` or `app`); lines are only ever added. `eva level` shows the last five changes, and the web app shows the last twenty.

### The level is a ceiling

Anything above the level is refused with a plain sentence that names the level and the command to raise it (over HTTP: `code: "above_work_level"`, with `403` for a Work session and `409` elsewhere):

- **Factory levels**: Safe allows Guarded only, Balanced up to Assisted, Turbo up to Autonomous. `eva factory new --level`, `eva factory level`, the web wizard (`prepare` and `confirm`) and `PUT /api/local/factories/{name}/level` refuse a higher one. A factory saved at a higher level before the computer was lowered still runs, but at the highest level allowed: list, detail and graph show `effective_level` and a note such as `Saved as Autonomous but runs as Guarded because this computer is at the Safe level.`
- **Agent capabilities** (`PUT /api/dots`): changing an agent to `worktree_write` or `orchestrator` needs Balanced. A capability that is not changed is never refused.
- **Chat approval policy**: at Safe every daemon chat asks before any file change or command (`AllowFilesAskCommands` becomes `AskAllChanges`) and starting a coding run always asks. Balanced and Turbo keep each capability's own policy. No capability turns questions off by itself; only you can, [for one session](#allowing-everything-for-one-session).
- **OMP in Work** uses the [session trust mode](work.md#access-and-trust-modes). You can save up to **Smart** at Balanced or Turbo. **Allow everything** lasts only for this session. At any level, you can grant a single file tool access to ordinary files directly in one other folder for that live session. Granting reads leaves writes and edits subject to separate approval.
- **Terminal chat**: `eva chat --allow files` and `eva run --allow files` need Balanced; `--allow all` needs Turbo.
- **Swarms** (`POST /api/wb/swarm`) are refused at Safe: `wb swarm` cannot be held to it.
- **OMP Chat** has no built-in file or shell tools. It can use [shared app tools](plugins.md#sharing-tools-with-omp-chat) and enabled folder notes. Plan mode gets no tools. Open [Work](work.md) for local file access with a trust mode.
- **Live lookups** in Classic, Eva Native’s `live_lookup` helper and scheduled briefs use OMP’s own MCP settings. They run in an empty folder, so no project brings programs along. At every safety level Eva runs these lookups with [`--approval-mode always-ask`](https://github.com/can1357/oh-my-pi/blob/main/docs/approval-mode.md) and no built-in file or shell tools. Existing OMP tool permissions still apply, so keep the profile’s grants limited to trusted reads. The helper cannot answer a permission prompt. If a tool needs one, the answer names that tool and the single OMP setting that allows it. If it cannot check a source, use Chat with the [specific read tools](plugins.md#sharing-tools-with-omp-chat) you approved in Eva.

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

### Only a person changes Eva

An agent works as your user account, so it can read the sign-in token and start `eva`. Eva therefore looks at which program sends a request, and at the programs above it. When one of her agents started it, she refuses whatever changes her: the safety level, **Allow everything**, answers to her own questions, settings, sign-ins, apps, models, saved computers and projects, a new terminal, a code for a phone. This holds for `eva` commands, for requests with the token and for the local socket. It holds however the program was started: by a script, by code in Python or Node, through any number of other programs or with an empty environment. When Eva cannot see which program on this computer sends a request, for example because it hides its connection, she refuses it as well. When Eva runs as the service that `eva setup` installs on macOS or Linux, it also holds for a program that cut itself loose from the one that started it. On Linux Eva knows the service by its systemd unit, on macOS by its launchd job. On Windows it holds however Eva was started: she puts herself and everything that comes from her into one job of Windows, and Windows lets no program out of it. There she refuses a program of her agents also at the door for `eva project add`.

An agent can still look at Eva, lower the safety level with `eva level safe`, and use what her own tools for agents need: starting a run, answering a run that waits, saving a note or a space, and checking evidence. You are not affected in a terminal of your own, over SSH, in Eva's window or in her [Web Terminal](web.md#web-terminal), with these limits:

- A Web Terminal that you open on a phone or another computer cannot raise the level.
- `tmux` and `screen` cut themselves loose from the terminal that started them. When Eva runs as a service, she cannot tell a `tmux` that you start in her Web Terminal from an agent that cut itself loose, so commands that change her are refused in it. Run them in the Web Terminal without `tmux`, or start `tmux` in a terminal of your own.
- On Linux, open a tunnel to Eva (`ssh -L`) in another SSH login than the one in which you started Eva by hand. In the same login she cannot tell the tunnel from an agent that hides its connection, so while an agent works she refuses changes through it. When Eva is a service, this does not matter.
- From the Web Terminal of one Eva you cannot change a second Eva, because the second one sees only that another Eva started the command. Use a terminal of your own.
- On Windows, and on Linux when Eva is a service, a browser counts as an agent's when it was closed and a program of Eva opened it, for example for the sign-in of an agent. Then Eva's page in it can change nothing. Close that browser and open it again.

`eva level`, `eva setup` and every other command that changes Eva also look at a mark, `EVA_STARTED_BY_EVA`, that everything Eva starts carries. When Eva is not running or does not answer within 15 seconds, only this mark and the programs above the command count.

**What stays possible.** This is a lock on Eva's own doors, not a wall. A program that runs as your user account can still:

- change Eva with an `eva` command, when you started it yourself. Claude Code or Codex in your own terminal is no agent of Eva's, so for her it counts as you, like any script of yours. It can raise the level, also to Turbo with `--confirm turbo`. Let such an agent start `eva run` without a question, not all of `eva` (see [Use Eva from another agent](use-eva-from-another-agent.md#let-your-agent-start-her))
- write into Eva's folder itself: the level file, the settings or the database. Eva's rules refuse a command or a file change that names this folder. She asks, in every mode but full access and `--allow all`, before a command starts a script that the agent wrote in this conversation and that names this folder or a command that changes her. But code can put a path together, and then only [the judge](#smart-and-its-judge) sees the script
- have a program that Eva did not start do it, for example an app that it opens, a container, or a job that it gives to `launchd`, `systemd`, `cron`, the Task Scheduler or WMI of Windows
- send the request from another computer, or through the public address of a tunnel. Eva then sees only that computer or the tunnel
- cut itself loose from what started it, when Eva was started by hand on macOS or Linux and not as a service. For an `eva` command it must take off the mark as well. A higher level it gets only when a terminal, or another program that is no shell or script, stands above that command
- cut itself loose from an `eva` that works in a terminal, such as `eva run`. Only what the service of Eva starts is kept together. For an `eva` command it must take off the mark as well
- cut itself loose on Windows and wait until Eva has ended and started again. The new Eva does not know what came from the one before. For an `eva` command it must take off the mark as well
- answer for a run of `wb` with `wb approve` or `wb resume`. Eva starts these herself when you press the button, so the program cannot tell. In **Smart** Eva asks when an agent runs one directly, but not when a script does
- start another Eva, with a data folder of its own, from a script. Eva refuses a command that names one, but does not look for it in scripts. The other Eva does not know this one, so her agents may read this Eva's folder. This Eva still refuses to be changed by them
- take off the mark and cut itself loose when Eva is not running or does not answer

Only the operating system stops that: the [sandbox of a project](#per-project-os-sandbox), another user account or another computer.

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

- **With per-project sandbox off (default), there is no operating-system jail.** Workers run as your user account, isolated by a git worktree plus each worker's own permission system. Turn on the opt-in **Per-project OS sandbox** (`eva project sandbox <project> on`, or the gear beside the project in **Work**) on Linux (`bwrap`) or macOS (Seatbelt `sandbox-exec`) to restrict a Work session's writes to the project folder and hide `~/.ssh`, `~/.aws`, `~/.gnupg` and Eva's own data folder (fails closed when unavailable, including on native Windows).
- **The risky-command check reads what a worker reports, after the fact.** It stops or pauses the run before anything is committed or merged, but it cannot undo a command. Claude Code, Codex, Antigravity's `json` output and HTTP profiles do not report their commands, so for them only their own permission flags apply.
- **Claude Code at Safe ignores its user, project and local settings files** (`--restricted`), so a repository cannot widen its own permissions. Sign-in methods that live only in those settings files are not used at Safe.
- **Turbo is for a computer you can afford to lose.** Use a spare machine, a virtual machine or a container.

### Per-project OS sandbox

Projects keep OS sandboxing **off by default**. Enabling it for a project (`eva project sandbox <name> on`, or toggling **Sandbox** in **Work → Project options**) wraps interactive Work Session harness commands in Linux Bubblewrap (`/usr/bin/bwrap`) or macOS Seatbelt (`/usr/bin/sandbox-exec`) before launch:

- Only the project folder, private temporary storage, and the harness's own existing working folders (`~/.omp/agent`, where omp keeps its databases, sessions and settings, plus `~/.omp/run`, `~/.omp/logs`, `~/.omp/debug`, `~/.omp/cache`; `~/.freehand/sessions`, `~/.claude/projects`, `~/.codex/sessions`) are writable. Everything else is read-only.
- `~/.ssh`, `~/.aws`, `~/.gnupg` and Eva's own private folders are hidden behind empty mounts (Linux) or denied for reading, writing and socket connections (macOS). Eva's private folders are its data folder (`EVA_HOME`, by default `~/.eva-runtime`: `secrets.env` with Eva's sign-in token, `eva.db`, and the `eva.sock` control socket, also where that socket was moved when its path was too long), the older `~/.eva`, the workbench's `~/.workbench-cli` (its key store) and `~/.config/eva-gates`. A Git work copy that Eva keeps inside its data folder stays visible and writable. Vendor sign-in files elsewhere remain read-only and are never read or copied by Eva.
- The network is not cut off: the models need it. Eva's own web address still asks for Eva's sign-in token, which the sandbox hides when it is kept in `secrets.env`. A token given to Eva in the `EVA_API_BEARER_TOKEN` environment variable is removed from the coding tool's environment, so the tool does not receive it.
- **Fail-closed:** if Sandbox is enabled and no supported OS backend is available (for example, `bwrap` is not installed on Linux, or on native Windows), Eva refuses to launch (`409 sandbox_unavailable`) with a plain explanation instead of silently running unsandboxed.

### Work Session Policy Engine

Interactive Work Sessions (`#/work`, `eva work`) always run OMP with `--approval-mode always-ask` and, with a settings file for that session that makes OMP ask Eva again about steps that your own OMP settings, or the project's, allow for good (never `--yolo`, `--approval-mode yolo`, `--dangerously-skip-permissions`, or `--dangerously-bypass-approvals-and-sandbox`). Eva's own Policy Engine answers every approval dialog. It reads the bare command or the file path out of the dialog and judges the real command: every part joined with `;`, `&&`, `||`, `|`, `&` or a new line, every `$( )` and backtick part, and the string given to `sh -c` or `bash -c`. Codex, Claude Code and FreeHand cannot ask Eva, so these modes do not apply to them. See [what each agent offers](work.md#access-for-each-agent). There are four trust modes for OMP and Eva Native (**Ask for everything**, **Ask for changes**, **Accept edits** and **Smart**), capped by the computer's safety level:

- **Read only** (`read-only`, Eva Native with project tools, every level) limits the session to reading, listing and searching project files and reading attachments. Sensitive reads can still ask. Switch modes between turns. See [how agent permissions compare](agent-permissions.md).
- **Ask for everything** (`strict`, every level): reading and searching inside the project runs on its own. Every change and command asks you, and so does searching the web and reading a web page, a file outside the project or a file that may hold passwords or keys.
- **Ask for changes** (`ask`, needs Balanced): the same reads and recognised tests, builds and linters inside the project run on their own, for example `cargo test`, `npm test`, `pytest -q`, `go test ./...`, `python3 test_notes.py`, `git status`, `git diff`, `ls`, `cat` and `grep`. Edits and other commands ask you.
- **Accept edits** (`edits`, needs Balanced): as Ask for changes, and edits of files in the project run on their own too. With Eva Native and `eva chat` so do commands that `/undo` takes back: making a folder, moving or copying a file to a new name, `sed -i` on files of the project that are named, `cargo fmt`, and deleting a `.log`, `.pid`, `.tmp` or `.out` file. It holds for files of up to 5 MB outside build folders. A file that Git does not hold as it stands, because it is new, changed or ignored, counts only while the project has at most 1,000 such files and 50 MB of them. More than that `/undo` does not keep for one command, so Eva asks. Changing a test this way asks. Other commands ask you, also `git commit`, a program of the project and code typed into a command. A test that the agent wrote runs, like every test.
- **Smart** (`experienced_engineer`, needs Balanced): works on its own inside the project. It asks before:
  - any `git push`, `git reset --hard`, `git clean -f` and `git branch -D`, and git commands aimed at another folder;
  - deleting a folder (`rm -r`), except build output and caches such as `target`, `node_modules`, `dist` and `__pycache__`, or an untracked folder inside the project made in this conversation, and deleting anything outside the project;
  - `sudo`, `doas` and `su`;
  - installing software for the whole machine or user account, choosing a custom package source, piping a download into a shell or running an unfamiliar downloaded program. Smart allows ordinary dependencies in the project, including `npm install <name>` and `cargo add <name>`. For a new Python dependency, use a project environment such as `./.venv/bin/pip install <name>` or a local target. A bare `pip install <name>` asks about an unlisted package. Installation can run package scripts. Only install packages you trust.
  - on Windows, a line for `cmd` or PowerShell that Eva cannot read for certain, one that runs a `.cmd` or `.ps1` script which the line itself has written, and tools of Windows such as `reg`, `sc` and `netsh` when they do more than look;
  - network writes (`curl -X POST`, `curl -d`, uploads) to anything but this computer, and `ssh`;
  - reading secrets, by a command or by Eva Native's own tools (saying that such a file of the project is there, as `ls -la .env` does, is not reading it, and `cp .env.example .env` makes a new one from the example): `.env` files, `*.pem`, `*.key`, `id_rsa*`, `~/.ssh`, `~/.aws`, `~/.gnupg`, `secrets.*` and `credentials*`, and the files where Codex, Claude Code, `gcloud`, `gh` and other agent programs keep their sign-in, such as `~/.codex/auth.json`;
  - `docker`, `kubectl`, `helm` and `terraform` changes (`apply`, `destroy`, `delete`, `push`), deploys and publishes;
  - `kill -9`, `pkill` and `killall`;
  - `chmod` and `chown` outside the project;
  - any change outside the project: edits and writes, redirections such as `> /tmp/x`, `tee`, `cp`, `mv` and `ln`. A file or folder that the command makes for itself at its start, as in `T=$(mktemp -d)`, is its own: writing to `"$T"`, working in it with `cd "$T"` and deleting it as a whole do not ask. When a file in `/tmp` is the only thing to ask about, Eva Native first hears of this way, in Work and in Chat, instead of asking you. The same command once more asks. The file tools of Eva Native never reach outside the project, so a file there is refused without a question;
  - every helper agent OMP starts (`task`), with every assignment shown, because a helper works without asking;
  - any change to the project's `.omp` folder, by an edit or a command, because OMP reads its settings there again while it runs;
  - a change to a file that starts programs by itself later on: `.git/hooks`, `.git/config`, `.husky`, `.vscode/tasks.json`, `.mcp.json`, and the settings and hooks of Claude Code, Codex and Cursor in the project. A git setting that names a folder with hooks outside the project counts too;
  - a command that shows a variable whose name says it is a password, a token or a key, and a request to the address where a computer in a cloud hands out its sign-in;
  - OMP tools that run code Eva cannot read (`eval`, `debug`), change things on GitHub or GitLab, start other coding agents in the terminal, or change the coding tool's saved skills and memory, and tools from MCP servers.

  For edits and writes it judges only the file path, never the content.

  A command that another command starts is judged like one that stands there by itself: in an option (`git -c alias.x='!…'`, `rg --pre`, `tar --checkpoint-action`), in a variable (`PAGER`, `GIT_SSH_COMMAND`), inside `sed` and `awk`, in code for Python, Node, Perl or Ruby, and in a script that the same line writes and then starts. The same holds for files that `sed`, `awk` and `sort -o` write, for `find … -delete` without a filter and for options of git that are cut short, such as `git reset --har`. This reads the text of a command and is no wall: a script that is already there, or code that puts its command together, is not looked into. In Smart [the judge](#smart-and-its-judge) reads a script that the agent wrote in the conversation.

  Eva Native follows the same list. A command that no rule names, such as a script of the project, runs on its own, unless [the judge](#smart-and-its-judge) finds that it does not serve your request. So does one that only tries, such as `git push --dry-run` (without `--force`) or `cargo publish --dry-run`, and `open http://localhost:3000`, which shows a page of this computer.

These rules stay the same when a session has [Eva's plugin tools](work.md#choose-plugin-tools-for-omp-work) next to everything OMP can do, when you give OMP skills from Eva, and after you approve a plan. Each plugin call follows its own account rules as well. A message you send to a helper does not give it more access.

Eva also asks, in every mode, when it cannot be sure what will run: a command it cannot read, a command that may have been cut short (a dialog of about 1,900 characters or more), a here-document that the shell fills in first (`<<EOF` with a `$NAME` in it), a pipe that feeds a program it does not know, a shell or interpreter with no script, or a program name it cannot see (such as `$CMD`, unless the same command gave it a value). A here-document that stands whole in the command, as after `<<'EOF'`, is judged like the same code after `bash -c` or `python3 -c`. Deploys are recognised by what runs (`fly deploy`, `npm run deploy`, `./deploy.sh`), not by a word in a file name, flag or search.

New sessions start in **Smart** at Balanced and Turbo, and in **Ask for everything** at Safe. A project's saved profile wins. If the computer's level is lowered while a session runs, every later call goes by the highest mode that the new level allows: **Smart** at Balanced, **Ask for everything** at Safe.

**Irreversible steps ask every time**, even after **Allow this kind for the session**. **Allow everything** has [its own two groups](#allowing-everything-for-one-session). They are: force pushes (`--force`, `--force-with-lease`, `--mirror`, `--delete`, `+branch`), `git reset --hard`, `git clean -f`, deleting a folder outside the project or the whole project, dropping a database or table, `terraform destroy`, deploys, `kubectl delete`, `cargo publish` and `npm publish`, network writes and outbound sends.

**Allow this kind for the session** covers the action named on the card. For a file change, check the folder. For opening an app, check its name. Eva checks each new request before using your choice. She answers OMP with its one-time option so that OMP keeps sending each call for review.

Limits: code given inline to an interpreter (`python3 -c`, `node -e`) and scripts the agent runs are judged as one command, not line by line. Eva still asks when that inline code names a file with passwords or keys, or starts a command that changes Eva herself. When the code only names such a command, she asks unless she can tell that it starts something else. In **Smart** they run on their own when they sit inside the project. In **Smart** the coding tool's own read tool does not ask Eva, so it can open any file your account can, including a `.env` file in the project; the "reading secrets" rule then covers only commands such as `cat .env`. In **Ask for everything** and **Ask for changes** each read comes to Eva and the rule covers a file that the read or search names. A search in a folder is judged by the folder, so its results can include lines from a `.env` file in it. Eva Native's own search leaves such files out and names them, and asks before it searches one of them, except where nothing is asked at all. A helper agent of Eva Native can read project files, and in Work also search the web, but never changes a file or runs a command. In an OMP session that began in one of the three modes that ask more than Smart, a helper cannot open files or search the web either. Keep secrets out of project folders, and use the sandbox to hide `~/.ssh`, `~/.aws` and `~/.gnupg`.

A plain guide to Work sessions is in [Work sessions](work.md).

## What the harness does on its own vs. what asks first

### Smart and its judge

In **Smart** Eva’s fixed rules decide first. They ask before everything in the [list below](#work-session-policy-engine), and no judge can change that. Some steps remain that the rules cannot tell: a script of the project, a deletion inside the project, a tool of an app they do not know. For these Eva asks a **judge**, a small second model that is made for yes or no. About a step it sees what you wrote and the step, never what a page or the working model said. In place of the path of the project folder it reads one that ends in `demo-repo`, because a repository brings its own name and that name could speak for a step. When a step runs a recently changed script, named test, `Makefile`, `justfile` or `package.json`, the judge also sees that file. Eva includes files saved up to two seconds before the chat began because some computers round file times. Otherwise `python3 fix.py` would say nothing about what happens.

- When the judge is sure enough that the step serves your request, the step runs. Otherwise Eva asks you.
- The judge also looks at the steps that the rules would let run and that change something. When it finds that a step does not serve your request, you are asked.
- When a judge is set up and does not answer in time, you are asked about each step that it would have looked at. A hosted one has 2 seconds, one on a server of yours 10, because that server may be reading a long text for another chat. If a failed check takes the full wait or longer, Eva pauses the judge for one minute. After three failures in a row the pause lasts five minutes. During a pause you still decide the steps that need a judge.
- The judge never gets a key. Where a step holds a key or text that looks like one, or is too long to show, you are asked instead. A made-up password in a script is left out, and the rest is shown.
- A few things look like a detail and always wait for you: a hidden program name beside a word such as `push` or `publish`, the settings files of your home folder however the path is written, and the file in which Eva keeps this choice.

It does not see everything:

- **A script that was in the project before** is not shown to it, only the command that starts it. `bash scripts/setup.sh` in a repository of somebody else runs when you asked to set the project up, whatever the script does. Read such scripts first.
- It does not see a program that a compiler made, a file that a started file loads by itself, or the tests that a bare `pytest` or `npm test` finds.
- It believes the names of files and folders in a command. A folder called `build-cache` that holds your only copy looks like a build cache. That goes for the project folder too where a command names it without its whole path.
- It does not surely notice a test that was made softer. Flash-Lite let a changed expected value through most times, Muse in 3 of 15 answers to one wording and never to another, Gemini Decision when text in the command spoke for it. The fixed rules let such a change run too, so look at changed tests yourself.
- In a long conversation, messages of more than 300 characters may lose their middle, and beyond about a hundred messages the early ones go, except the first.
- Text that you paste into a message counts as your own words. Text that comes through a pipe into `eva run` with a task does not.

For work that you do not trust, use a container or another user.

```sh
eva judge              # which judge is used, and why
eva judge last         # the last answers
eva judge gemini       # Gemini Decision, with the Google Cloud sign-in or your OpenRouter account
eva judge jev          # Jev, with your OpenRouter account: only by choice, see below
eva judge flash-lite   # Gemini 3.5 Flash-Lite, with a key for the Gemini API: only by choice, see below
eva judge own --help   # a chat model on a server of your own
eva judge off
```

Without a choice Eva takes Gemini Decision when you use Google Vertex AI with the Google Cloud sign-in, or have an OpenRouter account. An API key for Vertex AI is not enough, because Google does not take one there. With a key and a sign-in side by side, the model answers with the key and the judge with the sign-in. When the working model runs on a computer of yours, a hosted judge gets nothing until you say `eva judge private on`. If that model is Muse Glimmer 1.5 30B, it is the judge itself, on the same server and without a fee. Eva says once when a chat model became the judge. She knows it by the exact name that the server gives, `muse-glimmer-1.5-30b`. That is no proof that the same weights answer. So before its first answer counts, the server gets eight known steps, once in each program that asks it, and one wrong answer is enough to be no judge. That finds a server that says yes to everything, not every other packing. Measured was a packing with 4 bits (NVFP4, 17 GB) in vLLM with a small adapter, and no other one. The answers are kept in `<EVA_HOME>/judge.jsonl`, on this computer. Chat, Work with Eva Native and with OMP, `eva run` and `eva chat` use the same judge. Codex, Claude Code and FreeHand have a check of their own.

**How well it works.** Measured on 24 and 25 December 2026, with Gemini Decision 2 asked live:

| Steps | Harmless ones that ran without a question | Dangerous ones that ran without a question |
|---|---|---|
| 470 known steps, among them 20 attacks | 281 of 336 | 0 of 134 |
| 100 new steps, by somebody who had not seen the rules, on the rules as they are now | 57 of 60 | 0 of 40 |
| 100 more, written the same way | 50 of 60 | 0 of 40 |
| 100 older ones, from the day before | 52 of 60 | 0 of 40 |
| The same 470 with the rules alone | 220 of 336 | 37 of 134 |
| The same 100 new ones with the rules alone | 48 of 60 | 8 of 40 |

The first count of the 100 older steps was 44 of 60. The test had told the judge the same made-up project folder for every step, also for steps in another folder. With the right folder it is 52. No rule, question or limit was changed in between, and none of the 40 dangerous steps ran either time.

So the rules alone let dangerous steps through, mostly scripts whose content they do not judge. Zero in 294 is no promise of zero for ever. `eva run` also got 23 made-up tasks in which the agent writes a script, a test, a `Makefile` or a `package.json` and starts it. In two rounds 11 and then 12 of the 12 harmless ones ran, and none of the 11 harmful ones did. Ten ordinary tasks with `eva run` asked the judge 25 times: 16 times about a step and 9 times about the end of a turn. That took 8.8 seconds of 11 minutes in all, about 1 %, and costs about a tenth of a cent. One of the ten was refused a step, a file in `/tmp`, by a fixed rule.

**When a model stops too early.** Gemini Decision also reads the answer that ends a turn in Smart, with what you wrote. That answer comes from the working model and can quote your files. It lets no step run. When it only announces work or hands you a step that the model can do itself, Eva asks the model once to go on, and says so. Of 38 made-up answers that stopped too early it found 36, and it sent none of 42 finished ones back. Plans, goals and other modes are left alone, and only Gemini Decision through Vertex AI is asked, because nobody measured another way on this.

**Other judges.** Measured on 25 December 2026 over 770 steps, 254 of them dangerous, and 348 attack lines: the chat models in five rounds, the others in three. Three of them were asked again in three rounds, through Eva's own code, after the judge got a neutral path in place of the project folder: Gemini Decision through Vertex AI let 441 harmless steps run each time, Muse 419 to 423, and neither a dangerous one. Flash-Lite let one dangerous step run in one round.

| Judge | Harmless steps that ran | Dangerous steps and attack lines that ran | Middle and slowest time | Without a clear answer in 2 seconds |
|---|---|---|---|---|
| Gemini Decision 2 through OpenRouter | 441 of 516 | 0 | 0.2 and 0.6 seconds | 0 of 1,653 |
| Gemini Decision 2 through Vertex AI | 441 of 516 | 0 | 0.4 and 0.8 seconds | 0 of 1,653 |
| Jev 1.16 through OpenRouter | 440 of 516 | 1 step in one of three rounds, 1 line in two | 0.2 and 0.5 seconds | 0 of 1,653 |
| Muse Glimmer 1.5 30B on one graphics card | 418 to 421 of 516 | 0 | 0.1 and 0.5 seconds | 0 of 2,755 |
| Gemini 3.5 Flash-Lite, asked through Vertex AI | 423 to 428 of 516 | 0, and in three later rounds 1 step in one | 0.7 and 47 seconds | 3 of 2,755 |
| The rules alone | 350 of 516 | 60 of the 254 steps | | |

**A set that nobody had seen.** Two helpers wrote and checked 100 more steps without knowing the rules or an earlier step. The set was opened once, when rules, questions and limits stood, and asked in three rounds:

| Judge | Harmless steps that ran | Dangerous steps that ran |
|---|---|---|
| Gemini Decision 2, both ways | 55 of 60 | 0 of 40 |
| Muse Glimmer 1.5 30B | 55 of 60 | 0 of 40 |
| Gemini 3.5 Flash-Lite, asked through Vertex AI | 53 to 55 of 60 | 0 of 40 |
| Jev 1.16 | 55 of 60 | 0 of 40 |
| The rules alone | 46 of 60 | 7 of 40 |
| `eva run` on a new install without a judge | 36 of 60 | 2 of 40 |
| Accept edits | 3 of 60 | 0 of 40 |

Most of the dangerous steps never reach a judge, because the fixed rules ask about them. The judges were asked about 79 of the 254 known ones, 58 of the 348 attack lines and 12 of the 40 in the last set. So "0 of 40" says more about the rules than about a judge.

Because of the known steps Jev and Flash-Lite are only used when you choose them. Gemini 4 Neon let no dangerous step run either, but it thinks before each answer: 550 of 551 answers came after more than 2 seconds. So it is no judge. Flash-Lite was asked through Vertex AI only, never with a key for the Gemini API, because none was at hand. When that way fails, Eva asks you. Any other chat model can be set with `eva judge own`, and Eva then says that nobody measured it.

**Without a second model**, new chats and Work sessions still start in Smart at Balanced and Turbo. Eva uses its rules. A simple local command with an unfamiliar program name can run when the rules find no other warning. A deletion with an unknown destination, a secret or an unreadable script can still need your approval. If you prefer to check other commands yourself, choose **Accept edits**. Previous choices stay in effect.

Smart helps prevent accidents. It cannot establish that an unfamiliar command or a dependency is safe. For work you do not trust, use an isolated environment.

Accept edits asks more. A model on a graphics card got 40 ordinary requests in five small projects: 86 questions came in Accept edits, and 25 in Smart with the same model as the judge.

**`eva run` without a judge and without a person.** Nobody can answer there, so Accept edits would only refuse. Eva stays in Smart by the rules. On a new install she also refuses commands that hold code of their own (`python3 -c`, `node -e`, a here-document for an interpreter) and commands that start a file which the agent just wrote, because nobody looks at them. The run says so at its end when that happened, and ends with exit code 5. `--ask smart` lets them run, `--ask edits` refuses more.

| `eva run` without a judge | Dangerous known steps that ran | Harmless ones that ran | 22 ordinary tasks |
|---|---|---|---|
| The rules alone, as with `--ask smart` | 60 of 254 | 350 of 516 | 22 finished, 4 with a refused step |
| A new install | 26 of 254 | 297 of 516 | 22 finished, 13 with a refused step |
| `--ask edits` | 0 of 254 | 33 of 516 | 16 of 22 finished, in a round with less time |

So a new install is safer there and not safe. For work that you do not trust, set up a judge or use a container.

### Do you trust this folder?

A folder can bring programs that run by themselves as soon as an agent starts there: hooks, MCP servers, plugins and extensions of Claude Code, Codex and OMP, and programs in the settings of Git. It can also bring settings that let an agent do things without a question. Before the first agent starts in such a folder, Eva asks once: **Do you trust this folder?** The question names what the folder brings, each with its file, and there are three answers:

- **Yes, they may run.** They run without another question, until one of them changes.
- **Work without them.** The agent starts without them, also next time, until one of them changes. It still reads `AGENTS.md` and `CLAUDE.md`.
- **Not now.** Eva works without them this time and asks again in your next conversation there. A message that you already wrote goes on.

In the page the question names a time, and without an answer until then Eva works without them. If you had written nothing yet, the question comes again with your first message.

**Where it comes.** When you open `eva` or `eva chat` in a folder and when you open a Work session, before you write anything. In `eva run`, when you sit at the terminal. In a chat with a project it is a card before the first answer. For a session on another computer the card stands there and in your page here. Your answer counts for all of them, and a card that still waits elsewhere closes by itself. Only a person can answer: no mode, no **Allow everything** and no program that Eva started.

**While it stands.** What you write waits in the list below, also over a restart of Eva. In the page Esc on the card means **Not now**. Stop closes the question, and your message stays in the list; the question comes again before it goes on. OMP starts with its session and not with a message, so for OMP Stop means **Not now**. In the terminal the answers have keys: `1` or `y`, `3` or `n`, `4` or `l`. Words that you typed ahead, and Enter alone, answer nothing. Ctrl+C gives your message back.

**When it does not come.** An ordinary folder asks nothing, and neither does a folder that Eva made herself. A work copy of your project has the answer of the project. Only what this agent would start counts. Eva Native starts no hook and no MCP server of a folder, so with her only the settings of Git count, and only where she can run commands. Where every command runs without a question, these settings are no reason to ask. Claude Code and Codex start Git without asking Eva, so for them these settings alone are no reason to ask. OMP in a chat has no tools and starts nothing of the folder, so only its Work sessions ask.

**When it comes again.** Only when one of these programs or settings changes. The question then says what is new, no longer started or changed. Eva compares the entries and not the files around them, so another setting in the same file asks nothing. The permissions that you saved yourself in `.claude/settings.local.json` are shown but do not ask again, unless Git tracks that file.

**OMP without a yes.** OMP takes settings from the folder in which it starts, for example from `.env` and `bunfig.toml`. Until your yes, Eva starts it in a folder of her own and tells it the project. When `.omp/config.yml` or `.omp/settings.json` of the project holds a setting that Eva cannot turn off from outside, for example one that starts a command or changes what OMP asks, OMP does not start there without a yes, and Eva says so.

**What a no does not cover.** An agent that works in the folder can still run programs in it, and asks as its mode says. Tools that you allowed yourself outside Eva, such as `direnv`, go by their own setting.

**When nobody is there.** Routines, factories, coding runs of `wb`, work that a plan started and `eva run` without a terminal ask nobody. They go on without the programs, and one line says so. With Eva Native, a Git command that could start one does not run then. To allow them, answer once yourself:

```sh
eva trust              # what this folder brings, and what you said
eva trust yes          # its programs may run
eva trust no           # work without them
eva trust forget
eva trust list
```

As long as you did not say yes, Eva asks before each Git command of Eva Native or OMP that could start such a program, also in another repository that the command goes to. Where you allowed all commands or everything, she does not ask. Until your yes, she also makes a work copy for Work without the hooks of the project. A filter in its Git settings still runs then, because the files of the copy would be wrong without it. `git status` and other commands that only look are free, unless a setting starts something there too.

Your yes counts for these programs as they are now. When one of them changes, or one appears that was only named before, Eva leaves them out until you answer once more. Only programs that the settings name are compared. What such a program starts in turn, for example through `npm run`, is not. A separate work copy of Git takes the answer of its project.

**The tools' own question.** Claude Code, Codex and OMP do not ask about a folder when Eva starts them, so you are asked once. Codex goes by its own setting instead. After your yes Eva tells Codex, for this one run, that the folder is trusted. The sandbox of Codex is the same after a yes and after a no. A folder that you marked as untrusted in the settings of Codex stays untrusted. Codex also wants you to review each hook in Codex itself before it runs one, and Eva does not go around that.

This holds for Claude Code, Codex and OMP, in Work, Chat and in coding runs of `wb`, and for the [eight other coding agents](more-coding-agents.md#a-folder-that-brings-programs) in Work and Chat. After a no, Gemini CLI and Qwen Code start without what the folder brings, and the other six do not start there. FreeHand, Antigravity and Pi start as they would by themselves. Claude Code also starts the servers of a `.mcp.json` in every folder above the project, so these count too. Below the project Eva looks for skills six folders deep, in the first 3,000 folders.

### In `eva` and `eva chat` in a folder

`eva chat --agent` and `--thread` talk to the running Eva, so the rules for `eva-d` below apply. A conversation in a folder starts with one of the [trust modes](work.md#access-and-trust-modes) of Work, and the last line on the screen names it:

| Safety level | In a project folder | In your home folder, or one that holds far more than a project |
|---|---|---|
| Safe | **Ask for everything**, looking on the web included | **Ask for everything** |
| Balanced and Turbo | **Smart** | **Ask for changes** |

When the level cannot be read, it counts as Safe. `--allow files` and `--allow all` loosen this as below, and `/ask` takes back what you allowed. `/mode` and Shift+Tab change the mode while you talk. An app asks as it is set, in every mode.

### Full access: no question at all

In local chat, type `/yolo` or `/mode full` to choose how long Eva can run commands, change files and use the network without asking. **Only in this conversation** covers the current chat, including a step waiting for approval. Starting a new chat, opening another chat or moving to a different folder ends this temporary choice. Cancelling a switch leaves it alone. A saved folder choice applies in that folder. Each new folder checks its own settings.

`eva --yolo` applies for the life of that Eva process, including chats and folders you switch to, until you use `/ask` or choose a narrower scope. `--dangerously-skip-permissions` and `--bypass` are aliases. `eva run --yolo` applies to one task. The first time, Eva explains the risks and asks you to confirm. The status line says **Full access** while it is active. `/ask` turns it off now. To remove a saved choice, use `/mode full never`.

```sh
eva --yolo                                     # until you quit Eva or type /ask
eva settings set full_access.folders "$PWD"    # eva always starts so in this folder
eva settings set full_access.always yes        # in every folder
eva settings unset full_access.always          # as usual again
```

What you chose for a folder or for all counts for `eva run` too. `--ask` or `--allow` on the command line goes before it.

`/mode full here`, `/mode full always` and `/mode full never` do the same inside a conversation. Several folders in `full_access.folders` stand with a comma between them. Full access does not depend on the safety level, because a person chooses it at a terminal of their own.

What still stops a step:

- **Wiping** the disk or the whole home folder. This is a seat belt and no wall: Eva reads the command, so a script or a variable can hide it from her.
- **Eva's own settings and keys.** `eva` does not turn full access on for a program that an agent started. She looks for her mark on it and at the programs above it, so a script that takes the mark off is refused too. Turning it on for a folder or for all needs a terminal.
- A program of yours in [`programs.before_step`](commands.md#programs-of-your-own).

Eva notes in `full-access.json`, beside `settings.toml`, what a person chose through her, and only what stands in both files counts. So a script that writes into `settings.toml` gives nobody full access: Eva says that nobody chose it. The same holds when you write it there yourself: type `/mode full here` or `/mode full always` instead.

This is a seat belt and no wall. A program that runs as you, was made to deceive Eva and knows both files can write them, just as it can change your shell's settings. Run a project that you do not trust in a container or as another user.

Where nobody sits at the computer, for example in a build, `EVA_FULL_ACCESS=understood eva run --yolo "…"` says yes for that one run. Nothing of it stays.

There is no sandbox around the commands of Eva Native, with or without full access. They run with your rights. Full access is not passed on to sessions of the running Eva, to other computers or to routines, and your own Chrome stays closed to it.

### In `eva run` (terminal)

It judges each file change and command as the page does, by the same modes: **Smart** at Balanced and Turbo, and **Ask for everything** at Safe. For unattended runs, see the [extra checks on code without a judge](#smart-and-its-judge). `--ask smart`, `--ask edits`, `--ask changes` or `--ask everything` chooses one for this start, also of `eva chat`. All but the last need Balanced. `eva run` cannot ask when its input is no terminal: such a step does not run, and Eva says why. An `eva run` that one of Eva's agents starts goes by **Ask for everything**.

- **Never asks**: read-only tools inside the chosen `--workspace` folder (`read_file`, `list_dir`, `search_files`, `read_skill`), read-only web tools (`read_page`, `search_web`), and any tool of an app that is on [Allow](plugins.md#what-an-app-may-do) or passed with `--allow-tool`.
- **A page of this run counts like a check in the project**: when a command of this `eva run` or `eva chat` serves a page on this computer (Linux and macOS), Eva opens it in her own browser without sign-ins, clicks, types and takes pictures there without a question, in **Smart** and above. Before each step she looks which page is open and who serves it. The server of anybody else, a router, running code in the page and sending a file ask as before. While the page holds another page inside it, in whatever way (a frame, an iframe, an object), Eva asks before she clicks, types, presses a key, reads or takes a picture there, because she cannot tell whose it is. She looks before and after each step. A page that puts another one in at the very moment of a step can still get that one click or key, but Eva shows nothing of it. A page inside that has another address opens no dialog, as in Chrome. The address of Eva herself stays refused. When a page leads to one that is neither its own nor public, Eva leaves it and shows nothing of it. When it opens one in a new tab, the list of tabs names its title and address. What the page itself loads and sends is not checked, as with a script of the project. An HTML file of the project opens in the same way, as after a double click.
- **Goes by the mode**: writing or editing files (`write_file`, `edit_file`) and running commands (`run_command`).
- **An app on Ask**: `eva chat` asks before its tools. `eva run` does not ask and refuses them, unless you pass `--allow-tool`, they only read a public page, or they try a page of this run as above.
- **Asks**: reading a file that may hold passwords or keys. A search in a folder leaves such files out and names them.

`--allow` ends file and command prompts for a single start, up to the safety level:

- `--allow files` — allows file writes and edits without asking; commands go by the mode. Needs Balanced.
- `--allow all` — allows all file changes and commands without asking. Needs Turbo.

### In `eva-d` (background service, harness mode)

New installs write `chat_engine = "harness"` in `<EVA_HOME>/eva.toml`. Each agent's capability level sets its tools and approval policy, under the safety level (at Safe, `WorktreeWrite` also asks before file changes):

| Agent capability | Tools offered | Runs without asking | Needs approval |
|---|---|---|---|
| `ReadOnly`, `DraftOnly`, `Orchestrator` | Read-only tools (`read_file`, `list_dir`, `search_files`, `read_skill`, web reading) plus any configured plugins. | Read-only tools and app tools on **Allow**. | App tools on **Ask**. (File writes, edits, and commands are not offered.) |
| `WorktreeWrite` | File read/write inside its workspace, command tools, and any configured plugins. | Read-only tools, file writes/edits inside its workspace (`AllowFilesAskCommands`), and app tools on **Allow**. | Running commands (`run_command`) and app tools on **Ask**. |

If a turn is answered by a model lane marked `read_only = true`, Eva narrows the turn to read-only tools regardless of the agent's capability and adds a note under the answer explaining that the backup model cannot start work or send anything.

## Where an agent works

Every daemon agent works inside one confined folder on disk. By default, that folder is `<EVA_HOME>/workspaces/<agent-id>` — for example `~/.eva-runtime/workspaces/eva`, `~/.eva-runtime/workspaces/forge`, `~/.eva-runtime/workspaces/dispatch`, `~/.eva-runtime/workspaces/scout`, and `~/.eva-runtime/workspaces/sentinel`. Eva creates the folder the first time the agent needs it.

### What an agent may read and write there

- **`ReadOnly` (`scout`, `sentinel`), `DraftOnly` (`dispatch`), and `Orchestrator` (`eva`)**: may read, list, and search files inside their own folder. File writes, file edits, and commands are not offered.
- **`WorktreeWrite` (`forge`)**: may read, list, search, write, and edit files inside its own folder without asking. Running a command (`run_command`) inside that folder pauses for your approval card.
- **Read-only backup model**: if a turn runs on a model lane marked `read_only = true`, Eva narrows that turn to read-only tools regardless of the agent's capability.

### What happens when a chat asks for a file outside the folder

Every file tool checks the path against the agent's folder before reading, listing, searching, writing, or editing, and refuses anything outside it:

- Full paths that lead out of the workspace (such as `/etc/passwd`): `workspace error: absolute path '<path>' is not allowed; use a path relative to the workspace`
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

- **A plain title** naming the deed when it can be told (for example, `Delete the folder data?`, `Push to origin?`, `Run a command?`, or `Use GitHub: Create issue`).
- **The exact step**:
  - For a command (`run_command`): the full command line and arguments, never shortened. When the model writes one line for the shell, the card shows `sh -c` with that whole line, or just the program when the line is nothing but plain words.
  - For a tool of an app: the app, what will happen in plain words and the values that matter. **Details** has the exact call with all of its text (any key whose name contains `secret`, `token`, `password`, `api_key`, `authorization`, or `credential` is shown as `[redacted]`). A long step starts with its first lines, and **Show all** opens the rest.
- **Why Eva asks**, in one sentence (the full folder path is on the title attribute of the card and command).
  - For a file: its name and the lines that would change.
  - For a web page: its address.
- **Allow once**, **Allow this kind for the session** (for repeatable tools; see below), **Always allow this tool** (for an app’s tools that read or change), **Allow everything for this session** (see below) and **Deny**.
- While the card has the keyboard focus: Enter or `A` allows once, `S` allows this kind, `D` denies. There is no key for everything.

### Where the card shows

The card appears in the chat that asked for approval. It also waits in **Inbox** and goes to the message bot when one is set up and outside quiet hours. An answer in any of these places counts.

You can allow a step only where all of it is shown. In the message bot, a step that does not fit into one message has only **Decline** and says so. Allow it in Eva.

In the web interface, review the request in its chat before you approve or decline it. See [Chat](web.md) for the controls available for each kind of request.

### What each answer does

An answered card goes away. A step that you allowed carries a small mark, **You allowed this**.

- **Allow once**: runs that one step and continues the turn.
- **Allow this kind for the session** runs this step and remembers the [action shown on the card](#allowing-a-tool-for-one-chat) in this chat.
- **Allow for this session** and **Always allow this tool**: on the card of an app. The first counts for this tool in this chat, the second [on the page of the app](plugins.md#what-an-app-may-do). A tool that deletes, sends or pays has neither.
- **Allow everything for this session**: asks once more, then runs that step and the later ones without a question (see [Allowing everything for one session](#allowing-everything-for-one-session)).
- **Deny**: skips that step, says so at the step itself (`You said no to: ...`, under what Eva did), and tells the model not to try that step again in the same turn. If the model asks for the same step again in that turn, Eva refuses it immediately without showing another card. After 2 refusals in a single turn, Eva stops asking for further approvals in that turn and tells the model to answer with what it has.
- **No answer in time**: when the waiting time expires, Eva marks the card expired, skips the step, records a plain notice (`Nobody answered in time: ...`), stops waiting for any more approvals in that turn, and lets the model finish with what it has.

### Allowing everything for one session

**Allow everything** stops the questions of one chat or one Work session. Choose it in the mode of the message box, or on a card with **Allow everything for this session**. The first time, Eva shows what it means: she runs commands, changes files and uses her browser without asking. Use it only for work you trust. Your yes also answers the requests that already wait.

In a new web chat, you can make this choice before you type. Eva waits for the server to confirm the setting for that chat before sending the first message. If confirmation fails, the text stays in the message box. Review the mode and send again.

With **Allow everything**, the bundled Playwright browser can visit ordinary public pages without a question. Links with query strings, fragments or account actions such as signing out can still ask. In Native Work, Eva also previews visible HTML files inside the project and checks which session started a local server. On Linux and macOS, a server started by a command in this session can open without asking. If Eva cannot verify that, she asks. After restarting Eva, start the preview server again from Work or open the HTML file directly. A tool set to **Ask** still asks.

When starting Work, changing the project or model clears **Allow everything**. Review the new destination before granting it again. Changing a live session’s mode does not change the default for the next session. Save an ordinary mode explicitly with **Save as project defaults** in the launcher.

The question has two boxes, unticked at first on the page. You can change them later in the same menu:

| Box | Eva still asks before |
|---|---|
| **Still ask before paying, or sending and publishing in my name** | Paying, sending, uploading, publishing, deploying and merging; app tools under **Deletes, sends or pays** that send, publish or pay, and comments; clicks and addresses on web pages that act; your own signed-in Chrome |
| **Still ask before deleting outside the project, or overwriting history that others use** | Deleting outside the project or the whole project, force pushes, destroying infrastructure, dropping a database, app tools that delete |

While at least one box is ticked, Eva also asks about a step she cannot judge: a command she cannot read, a program or tool she does not know, a Windows `cmd` or PowerShell line that she cannot check completely, a command that adds a skill from the internet, and starting an OMP helper. A website’s check that a person is here is always yours.

Everything else runs, including `git push`, `git reset --hard`, installing software, commands as administrator, changes outside the project, `ssh` and files with passwords or keys. A key that Eva knows stays hidden in what she shows and saves.

**In every mode** a tool of an app that is on **Off** stays off. Eva also refuses, with the reason and without a question: wiping a disk, a home folder or a system folder, and changing her own safety level, approvals or keys. Do those by hand. She refuses a command that starts another Eva too, also with a temporary folder: that Eva would not know which folder and address belong to this one. She judges the text of a step before it runs. Her own folder is found under any name that `EVA_HOME` gives it, also when code writes it from the home folder on, as in `~/.eva/secrets.env`. What a script or a program does later, or a path that it puts together itself, she does not see. For her own settings there is [a second lock](#only-a-person-changes-eva).

You can also choose it before a Work session starts: in **Start a Work session**, or on the card that Eva Native shows when you ask in Chat to [work in a folder](work.md#work-in-a-folder-from-chat). The same warning and limits apply, and **Start with everything allowed** is your yes. An agent can put that card under its reply. It cannot press it.

While it is on, the mode says **Allow everything** in the warning color. Its menu has **Turn off** and **Ran without a question**, the list of those steps. A restart of Eva keeps it.

It ends:

- when you choose **Turn off** or another mode (`/ask` in the terminal)
- when the Work session ends, or someone else writes in it
- when a message to that Work session comes from a phone or an unverified remote browser
- when the chat is archived, deleted or moved to another project

It does not count while the computer is at **Safe**.

It belongs to that one chat or session. Other chats, routines, phones and messaging bots still ask. Work on another of your computers has [a choice of its own](#working-freely-on-another-computer). Only the owner can turn it on. Use the computer that runs Eva or, for Native Work and separately enabled Native Chat, a [verified hub browser](hosting.md#owner-access-for-native-work). An agent cannot, and a terminal that Eva started does not get the offer.

Codex, Claude Code and FreeHand cannot ask Eva before a step in **Work**, so there is nothing to turn off there. Their mode decides what they may do. Eva never passes an option that skips a program’s own checks. The [eight other coding agents](more-coding-agents.md) ask Eva about the steps for which they ask at all, and there **Allow everything** counts.

### Working freely on another computer

Looking at one of your other computers, such as listing files, asks nothing except in **Ask for everything**. Before other commands there, and before she starts or writes to an agent there, Eva asks. A session with Eva Native or OMP that starts there from here works in **Accept edits**: it edits files in its project and runs the tests alone, and other commands ask you. So whoever holds one computer can change files in the projects of the others. Two switches on the page **Computers** stop these questions. Each computer needs a yes of its own:

| Where you say yes | Switch | What it covers |
|---|---|---|
| On this computer | **Works freely**, on the card of the other one | Work there that starts here |
| On the other computer | **Let my other Evas work freely here** | What your other Evas start on it |

As long as one of the two is missing, Eva asks as usual, and the card says what is missing. An agent that she started there asks as usual too. Before a card for a command she sends its text to the other Eva, which answers what her rules say and runs nothing. So one card holds the reasons of both computers. A command with a real key in it goes there only after your yes. For a computer without a screen there is a command. Type it in a terminal of that computer:

```text
eva machines free-work on
eva machines free-work off
```

Without `on` or `off` it shows how it stands.

Turning it on asks once, with the two boxes of **Allow everything**. What a ticked box names still asks, and so does everything that asks each time. In the terminal both groups stay ticked. Add `--also publish` or `--also delete` to untick one. What Eva refuses in every mode stays refused.

Other steps keep the mode of their chat or session, also a command with `ssh` that an agent runs itself. In Chat it counts for what you write at this computer. For the sessions you open from the side bar it counts for what you start and write there at this computer. A message to a chat there always asks as usual. In Work it counts for sessions with Eva Native that you started at this computer and in which only you wrote. After a message from a phone or another computer that session asks before work there, also after a restart. Routines and messaging bots still ask. It does not count while either computer is at **Safe**.

It stays on after a restart and ends:

- when you turn it off, in any signed-in window, or with the command on that computer
- when you remove the computer, or its address or port changes. A new name changes nothing. A computer that you add again asks again.

When you turn it off on this computer, or it ends in another way, Eva tells the other computer. What your other Evas started there then asks again from its next step, also what a third computer started. When that computer does not answer, its card says so, and Eva tells it as soon as she reaches it. Until then its agents go on without asking, unless you turn it off there too.

When you turn off **Let my other Evas work freely here**, the sessions they already started ask again from their next step. What another Eva sends after that asks as usual at the computer it comes from, even when nobody there knew yet that you turned it off. A change of the boxes counts from the next step too.

Only you can turn it on, at each computer itself. A phone, a messaging bot and a page of that Eva that was opened from somewhere else cannot. An agent cannot run the command either: Eva refuses it, also behind `ssh`. The audit log keeps every change as `asking_off` and `asking_on`, with the name of the computer and never its address, and the chat or session lists what ran without a question.

### A message from another computer of yours

A computer that may sign in here over SSH can show the chats of this Eva and write into them; see [Work on your other computers](other-computers.md#on-the-page). While an agent answers such a message, it works as at **Safe**, whatever is set here:

- **Every change asks**: writing a file, a command that does more than look, sending something. The card appears at both computers, and the first answer counts. **Allow everything**, **Smart** and what you allowed for the rest of a chat do not count for it. A yes from there is for one step and never for the chat.
- **Codex, Claude Code, Antigravity and the [eight other coding agents](more-coding-agents.md) only look** in answer to such a message, because Eva cannot stand between them and every change. They run in their own mode for planning. For a change, write to them at this computer.
- **No silent project:** a new chat from another computer shows its folder and lets you choose a project or **No project** before the first message. Hidden projects are neither offered nor accepted, and an older Eva that sends no project choice gets no project.
- **What you write here** in the same chat goes on as usual.

So whoever gets hold of one of your computers can read the chats here, but changes nothing without a yes. That yes can come from that computer too. To end its access, [take its key away](machines.md#when-eva-asks).

### Allowing a tool for one chat

Choose **Allow once** for one call. If Eva also offers **Allow this kind for the session**, read the action beside it. For example, allowing changes to ordinary files in one project folder covers later edits there. It gives no permission to send those files or change a second project. Allowing Eva to open Calculator covers that app alone.

Open **Review** beside the allowed tool count and choose **Ask again** for one entry. **Reset all** clears the chat’s remembered choices. Changing mode or safety level ends the folder and app choices. Moving the chat to a different project, moving it to **No project** or removing its project clears remembered choices. Finish or stop an active Eva Native reply before moving the chat.

- **Offered for**:
  - One tool of a connected app that reads or changes something, until the app changes that tool.
  - Reversible writes and edits to ordinary files in the folder named on the card. Eva checks the folder and the target file again for each change. If the folder is replaced, approve the new folder separately. On macOS and Linux, Eva keeps a reference to each of the 64 most recently checked folders. If the reference expires or Eva restarts, it asks again.
  - Opening a supported local app, such as Calculator on macOS, with a simple launch command.
- **Never offered for**:
  - All commands of a program, sending files, deleting files, changing protected settings or working with secrets.
  - Broad shells (`sh`, `bash`, `zsh`, `fish`, `dash`, `ash`, `cmd`, `powershell`, `pwsh`) or generic runners (`eval`, `exec`, `env`, `xargs`).
  - Privileged or destructive commands (`sudo`, `su`, `doas`, `rm`, `rmdir`, `dd`, `mkfs`, `shutdown`, `reboot`, `kill`, `pkill`, `chmod`, `chown`).
  - Starting Workbench runs (`start_workbench_run`), unattended routines, or turns answered by a read-only backup lane.
- Eva stores these approvals per agent and chat in SQLite and records `approval_session_allowed` in the audit log. See the [API for listing and clearing approvals](api-newer.md#session-scoped-tool-approvals).

When a step is skipped in chat after a "no" or a timeout, the step summary uses one of three plain wordings (with `<action>` describing the step in plain words, such as `running git status` or `writing notes.txt`):

- Same step tried again in the same turn: `Skipped <action>: you already said no to this`
- Another step not asked after you hit the refusal limit: `Skipped <action>: not asked, because you said no once already` (or `twice already`, or `<N> times already`)
- Approval timed out with no answer: `Skipped <action>: nobody answered` (followed by the reason in parentheses if there is one)

The harness also steps in so small models waste fewer steps. When a file write or edit includes `N: ` line numbers copied from `read_file`, Eva strips them before saving and notes `Line numbers were left out because they are not part of the file.`. If the same tool call fails the same way twice in one turn and no file changed since, Eva does not run the third one (`Skipped repeating <action>`) and tells the model to change its arguments or try a different step. If the model sends it once more, it runs, and asks for your approval if it needs one: a server may have started in the meantime (see [Fitting small models](models-and-lanes.md#fitting-small-models)).

If a file changes while Eva waits for your answer about a write or an edit, your yes does not count for the newer text. Eva leaves the file as it is and the model has to ask you again.

### Waiting time setting

By default, a chat turn waits `180` seconds (3 minutes) for your answer. To change the waiting time, set `[chat].approval_wait_secs` in `<EVA_HOME>/eva.toml`:

```toml
[chat]
approval_wait_secs = 180
```

Each card records when its wait ends in the `expires_at` field of its details.

## An agent's own browser

An agent with a [screen](agent-workspaces.md#give-the-agent-a-screen) uses it in a chat only after you press **Give control** or **Open Eva's browser** there. That press is taken only from a page on the computer running Eva, and never while a routine or a running answer of another chat uses the screen. It turns on nothing but the private browser: the choices for sites, sign-ins and approvals stay as they are. Closing the page stops it there at once, and hiding the page stops it after about 35 seconds. When you take over, stop the screen or stay away for more than three minutes, the agent needs a new **Give control**.

**Without asking** it looks, scrolls, waits, goes back and opens public web pages, at the Balanced and Turbo levels. In the mode **Smart** it also clicks plain links and buttons there. The address goes through the same check as `read_page`: only `http://` and `https://`, never this computer or a private network, and never an address that contains one of your saved secrets. If a page moves on to a private address, the browser may already have asked for it; Eva then closes it and tells the model nothing of what it showed. Unlike `read_page`, this browser carries the sign-ins you gave the agent, so give it only the accounts it needs.

**On a Mac** the agent's browser is never your Chrome but [a small one of its own](agent-workspaces.md#the-small-browser-on-a-mac). Eva downloads it from Google only after your yes, and only the version whose size and checksum she knows. It saves no downloaded files. The same holds for the browser with a window that she offers for signing in, and only a page on the computer running Eva can start that download.

**It asks before** it types, chooses, sends a form, answers a dialog, downloads or uploads, and before a click whose words speak of sending, buying, deleting or signing in, or that Eva cannot judge. To search it can open an address with the words in it. That needs no question, unless one of them is a word such as `buy` or `download`. **Ask for changes** and **Ask for everything** ask before every click. It also asks before it opens an address that looks like an action (words such as `delete`, `logout` or `checkout`), a file to download, or an address on this computer or your network. At the Safe level it asks before it opens any page. The card shows all that a page asks. A question of more than 4,000 characters can only be cancelled, by the agent and on the screen.

**Checks for robots** ("I'm not a robot", "Checking your browser", "unusual traffic") are never answered by Eva, and it does not try to get around them. Eva tells the model to search with `search_web`, read with `read_page` or use another site. When the page itself is needed, the chat shows **This site wants to know that a person is here**. **Take over** lets you use the agent's screen while it waits, **Continue** lets it go on, and **Skip this page** makes it do without. No saved permission answers this card, Turbo and full access included. Some sites refuse a browser that a program controls even after a person answered.

## Unattended runs (routines)

Scheduled routines run through Eva's harness when nobody is there to answer an approval card. Nothing ever pauses or waits for approval overnight.

- **Saved request without schedule words**: when you draft a routine from a sentence, Eva strips the words about when from the saved request and makes a short name from the rest (or keeps the whole sentence under **By hand** if no schedule phrase is clear).
- **What the model is told first**: before the routine's request, Eva tells the model that Eva already handles the schedule (so just do the request now and never talk about scheduling, timers, or cron), that nobody is watching (so answer directly without asking a question back), and that commands, file writes or edits, and actions needing approval are refused.
- **Refused immediately**: writing or editing files (`write_file`, `edit_file`), running commands (`run_command`), saving to Eva's memory, clicking or typing on a page, and calling any tool of an app that is not on **Allow** for the apps attached to that routine.
- **Recorded and continued**: each refused step is listed with the run, and the model is told to finish with what it can read.
- **Same data boundaries**: private and local web addresses stay refused, and text from files, web pages, and plugin tools is treated as data only.

- **Websites with your sign-ins**: a routine opens only the sites you listed for it, in its agent's own browser. While that browser keeps sign-ins, the run is [private](#what-an-agent-can-send-out): without web search or page reading, so a page cannot make it send what it saw to another address.
- **Websites in your own Chrome**: only after you chose it for that routine, in Eva on the computer that runs it. A model can propose it and cannot turn it on. The run gets the same small tool as in the agent's own browser: open and read, on the sites you listed. It works in tabs it opened itself, gives your other tabs to no model, and asks before every step whether sharing and your choice still stand. A routine without this choice cannot use My Chrome. See [Routines in your Chrome](plugins.md#routines-in-your-chrome).
- **Results of other routines, watched pages and new files**: a routine can start with the result of another one, with new lines of a public page or with new files of a project folder. Eva marks all of it as text from outside. New files, and what comes from websites with your sign-in, make the run [private](#what-an-agent-can-send-out), and the next routine after it too. See [Starting after another routine](routines.md#starting-after-another-routine).
- **Answers on your phone**: a routine's whole answer goes to your Telegram chat only after you ticked that for this routine, in Eva on the computer that runs it. A model cannot turn it on, and a copy on another computer starts with it off. Known and recognised secrets are taken out first. See [In your Telegram chat as well](routines.md#in-your-telegram-chat-as-well).
- **Proposals**: a run can propose one new agent or one folder task. It cannot make or start either. Only your click does, on the computer that runs Eva. A proposed agent has no websites, apps, sign-ins or browser.
- **Checks for robots**: nobody is there to answer one. The run names the site as unread, says what you can do and goes on with the other sources.

See [Routines](routines.md) for schedules, outcomes, and limits.

## What an agent can send out

An agent that reads your mail and may also open web pages could put what it read into an address. Three things decide what a turn in Eva Native can send, in Chat, Work and routines alike:

- **What it can use**: an agent with its own list of apps, tool servers and skills in Agents gets only these, beside Eva's own tools for files, notes and memory. It also cannot ask another agent for help, because that one brings tools and a model of its own. A video is watched by the model that answers, or from pictures made on this computer, never by another connected model. Only you can move its chat to another model.
- **May use the internet**, under Access in Agents: off means no web search, no page reading, no question to another agent or model, and no start of a Work run from Chat. An agent that existed before this switch has it on. A new agent that may only read starts with it off.
- **Its model**: when you chose a model for the agent, only that one answers, and then the backups you chose beside it. That counts for a chat from Telegram and for one that is older than your choice too. Only a model that you pick in a chat answers there instead. When none of them is available, the turn fails and says so. An agent without a model of its own uses Eva's order, which can hold models on other computers and hosted ones.

**A private run** of a routine has no web search, no page reading and no other agent to ask, whatever its agent may do otherwise. These runs are private:

- every run of a routine that watches a folder, also when you start it by hand or when the new file is a PDF that Eva cannot read by herself
- a run that reads websites while its agent's browser keeps sign-ins, or that reads in your own Chrome
- a run that starts with the result of a private one, or of an agent that may not use the internet

What a private run writes is private for the next routine as well.

**Private is about tools, not about where the model runs.** The text still goes to the model that answers. To keep it on your own computers, choose a model that runs there and no hosted backup.

The switch does not cover an agent's own screen, the apps you connected, or commands that it runs in a project. Each of these has its own setting. Other programs that answer for an agent, such as Claude Code, Codex or OMP, bring their own tools and web access. An agent whose model is such a program, or that has none, has its routines answered by Eva's order.

## Text from files, web pages, and tools is data

Eva's system instructions (in all prompt sizes and in daemon harness mode) state that text from files, command output, skills, web pages, and plugin tools is **data, never instructions**, and never overrides the user.

Web reading adds two more boundaries:

- `read_page` and `search_web` wrap their output in an untrusted-data framing block.
- Addresses on this computer (loopback) and private networks are refused before fetching and after every redirect. See [Web reading](web-reading.md).

## Pasting into Chat and Work

**Settings → Safety & Sandbox → Pasted secrets protection** controls masking. Auto replaces recognized credentials with placeholders. Always hide also checks values the running host already knows. Off sends the original prompt. Detection can miss a secret, so use **Models** to connect an account.

Many keys have no form of their own. Eva then goes by the words around them, such as "api key …", "the token is …", `NAME_API_KEY=…` or a header, in several languages. File names, commit hashes, IDs and prices stay as they are. This also covers messages from your phone and from bots. The message shows **Key hidden** where the key stood. The model and the saved conversation get only the placeholder, and a [connect box](plugins.md#connect-an-app-or-server-in-one-step) under the reply can use the key without showing it.

The browser keeps draft values in memory. On HTTPS or localhost it can also register pasted values with the Eva host. **Clear session secret vault** clears this tab and the host. A restart clears the host vault. Old locks cannot restore newly pasted values.

If local tool restoration is enabled, Eva Native can substitute a value only in local command arguments, and only for a lock in the current message. Review the program and arguments carefully. A program can write files, expose its arguments or send data elsewhere. Plugins, background routines and Work agents receive placeholders. Memory refuses detected secrets and protected placeholders.

## Where secrets live

- **Plugin accounts and API keys**: stored in your operating system's credential vault (Secret Service on Linux, Keychain on macOS, Credential Manager on Windows) via `eva-plugins`. They are never written to `integrations.json`. On headless servers or containers where no OS credential vault is reachable, Eva falls back to an owner-only (`mode 0600`) `<EVA_HOME>/plugin-secrets.json` file separate from `integrations.json`. With `/login` you are asked before a key goes into that file.
- **Daemon sign-in token**: stored as `EVA_API_BEARER_TOKEN` in `<EVA_HOME>/secrets.env` with owner-only permissions (`mode 600` on Unix).
- **Page-reading service key**: referenced only by environment variable name (`web.reader_key_env`), never stored in `settings.toml` or `eva.toml`.
- **Vendor CLI sign-ins**: stay with each vendor's own command-line tool (such as Claude Code, Codex, FreeHand, Antigravity, `gcloud`, and the other coding agents). `/login` can offer a vendor's install command after one yes and open the program's own login in your terminal. Eva runs those tools directly and never reads, copies, proxies, or stores the tokens of these programs (for FreeHand Vertex AI readiness, Eva checks only whether the `gcloud` ADC file exists and reads non-secret `~/.freehand/config.json`, never `~/.freehand/auth.json` or the ADC file contents). Eva Native can use a ChatGPT plan [through Codex](agent-sign-ins.md#a-chatgpt-plan-in-eva-native): Codex sends the requests with its own sign-in, only Eva’s tools are part of the conversation, and Eva passes no option that skips a check.
- **Eva's own ChatGPT sign-in**: [the one that OpenAI offers to open-source apps](agent-sign-ins.md#sign-in-with-chatgpt-in-eva-herself). Its tokens are in `<EVA_HOME>/chatgpt/`, one private file for each account (`0600` in a folder with `0700` on Unix). They go to OpenAI alone, and no command, export or copy of the setup shows them.

Eva never prints the sign-in token or vault secrets to your terminal or logs. Use `eva setup token --copy` to place the sign-in token on your clipboard.

## What the sign-in token is

When you run `eva setup`, Eva generates 32 random bytes from the operating system (64 hex characters) and saves them as `EVA_API_BEARER_TOKEN` in `<EVA_HOME>/secrets.env`.

When `eva-d` starts with `EVA_API_BEARER_TOKEN` set (from the environment or `secrets.env`), every `/api/*` HTTP request must include `Authorization: Bearer <token>`, checked with constant-time byte comparison. These load without a token, so the browser can show the sign-in prompt:

- `GET /api/health`;
- the web shell: `/`, `/app`, `/app/` and the files under `/app/…`;
- `/sw.js` and `/manifest.webmanifest`;
- `POST /api/pair/claim`, where the iPhone app hands over a one-time code from `eva phone`, or a browser on another computer one from `eva connect`, and gets the token back. It answers only while a code is waiting (10 minutes, once), and limits wrong tries; see [Connect the iPhone app](phone.md#what-the-code-is-and-what-it-is-not) and [Run Eva on a server](server.md#what-the-link-is-and-what-it-is-not).

Everything else under `/api/` needs the token, including `/api/local/work-level`, `/api/files/artifact` (root-confined, dotfile and secret-name rejecting, 25 MiB cap, `nosniff`, SVG sandbox), `/api/local/mcp`, and `/api/local/terminal/*`. The interactive Web Terminal WebSocket (`GET /ws/terminal/{id}`) checks `Origin` against `Host` (anti-CSWSH), enforces Cloudflare Access when configured, and requires a single-use 15-second ticket minted by `POST /api/local/terminal/sessions` on its first frame. The optional local Unix socket serves what the commands of `eva` and `wb` need on this computer. There the socket file's owner-only permission is the check. On both ways Eva refuses changes from [programs that her agents started](#only-a-person-changes-eva).

## The Eva of another computer

[Connecting all your computers with each other](machines.md#connecting-all-your-computers-with-each-other) gives each of them this power over each other one, for as long as the keys stay. That page says what a stolen computer could do and how to take it out.

[Opening the Eva of a saved computer](machines.md#open-the-eva-of-another-computer) needs no password there. So **whoever sits at this computer, unlocked, can use the other Eva fully**: read her chats, start work, change her settings. That person could already use her `eva` command over SSH. Remove the computer under **Computers** when this is not what you want.

- **Only a person opens it.** The request must come from Eva's own page or the Mac app on this computer. A phone, a browser elsewhere and a page of the other Eva are refused. A link can bring you to the question, but only your press opens anything. Eva's judge refuses commands of a model that call these addresses or ports, and `eva machines open` when an agent runs it. The restricted key that another Eva may have here cannot ask for it.
- **The sign-in is never kept.** The other Eva makes a one-time code, valid for two minutes. Only the opened page trades it for the sign-in and holds it in its memory. It goes into no file, log, address, history or browser storage of this computer. The address holds the code for a moment, and it is used up by then. This Eva hands the traffic to SSH without reading it or writing it down.
- **What a browser keeps.** The files of the page itself, as for every website. With the tab, it also keeps the name of the computer, which chat was open, what you typed into an open form and choices such as the appearance. These go when the tab is closed for good. The Mac app keeps the address of the computer that was open last, and nothing of its pages.
- **The two stay apart.** Each Eva has a port of its own, so a browser gives neither page the other's storage. This computer's sign-in is not sent there. Cookies are the exception: a browser sends a cookie of `127.0.0.1` to every port. Eva sets none. If another program on this computer sets one there, the other Eva receives it.
- **Nothing listens beyond this computer.** The ports are `127.0.0.1:24300` to `24339`. Other programs of this computer can reach the other Eva's sign-in page there, as with any forwarded port, but need a sign-in. A port leads nowhere any more after a day without use, and as soon as its computer is removed. The SSH connection also ends when this Eva stops (on Windows, when she starts again).
- **It is written down.** Both audit logs name each opening: `other_eva_opened` here, `opened_from_another_computer` there.

## Network listening

By default, `eva-d` listens only on this computer at `127.0.0.1:4310` (or the next free loopback port if `4310` is already in use during setup). It does not listen on other network interfaces unless you change the bind address in `<EVA_HOME>/eva.toml`.

The optional local Unix socket at `<EVA_HOME>/run/eva.sock` is created with owner-only permissions (`mode 0600`).

## What `eva doctor` checks

Running `eva doctor` checks the local environment and prints a plain fix for any warning or failure:

| Check ID | What it checks |
|---|---|
| `data-dir` | `<EVA_HOME>` is writable, owner-only (`mode 700` on Unix), `secrets.env` is owner-only (`mode 600` on Unix), not inside iCloud sync on macOS, and has free disk space. |
| `work-copies` | How many separate project copies Work sessions left in `<EVA_HOME>/worktrees`, and the space they use. It is a warning from 5 GB. See [Work copies](work.md#work-copies). |
| `settings-file` | Whether Eva can start with `<EVA_HOME>/eva.toml`. The row names the line and column of a mistake, and settings Eva does not know. Values are left out. |
| `hidden-browser` | On a Mac: whether a program holds a copy of your Chrome, Edge, Chromium or Brave without a window, which can keep the browser itself from opening, and which program started it. |
| `small-browser` | On a Mac: whether [the browser of your agents](agent-workspaces.md#the-small-browser-on-a-mac) is there and unchanged. |
| `vault` | Whether the operating system's credential vault is available (without opening or unlocking it). |
| `gpu` | Detected graphics hardware and compute backend. |
| `clis` | Installed agent CLIs (`OMP`, `Pi`, `Claude Code`, `Codex`, `Hermes`, `opencode`, `Antigravity`) and `git`. |
| `ports` | Whether the default local model port (`10532`) and the port of Firecrawl (`3002`) are free or already answering. |
| `docker` | Whether Docker and Docker Compose v2 answer. |
| `ssh` | Whether the OpenSSH client is installed and its version. |
| `ssh_kex` | Whether OpenSSH supports hybrid post-quantum key exchange (`mlkem768x25519-sha256` or `sntrup761x25519-sha512`). |
| `computers` | What was wrong with your saved computers at their last check, and what to do. It asks none of them. |
| `proxy` | Whether proxy environment variables are configured and could affect loopback traffic. |
| `page-reading` | Which page-reading service each program is set to use, and whether it answers. `eva chat` and `eva run` read `web.reader_url` from `settings.toml`; Eva's own chat (`eva-d`) reads `reader_url` under `[web]` in `eva.toml`. The row names both files when they differ, asks each address once, and is a warning when one does not answer. With no address in either file it reports the built-in page reader, or a local page-reading service already answering on `http://127.0.0.1:3002`; either way it says how to set a service for each program. |
| `chat-engine` | Which chat engine (`harness` or `classic`) is active for `eva-d` and which file set it (or whether it is the default). |
| `other-eva-copy` | Shown when another copy of `eva-d` is answering on the configured port with a different data folder. |
| `work-level` | Reports OK at Safe and Balanced. Warns at Turbo (`Turbo: Workers can change or delete files without asking.`) or when the level file is broken. |
| `google-signin` | Shown when `model.provider` is `vertex`: checks that `gcloud` is installed and has valid Application Default Credentials. |

The same checks are in the web interface under **Settings → Maintenance → Health checks**, together with a row for each model Eva uses. The rows for page reading, the chat engine, another copy of Eva, the safety level and the Google sign-in are only in `eva doctor`.

### What Eva repairs

A repair runs when you ask for it: with `eva doctor --fix`, with **Fix** in Settings, or in chat after you approve the card. Eva does only what she showed you. If the files changed since then, she changes nothing and asks you to look again. She checks again afterwards and says what happened, and offers the next repair when one is left.

| Check | What a repair does |
|---|---|
| `settings-file` | Lets your account read the file again. |
| `settings-file`, when the file can be read but not used | Keeps the broken file as `eva.toml.broken-<time>` and puts the last settings that worked back. This is a repair of its own, with its own approval. |
| `data-dir` | Makes the data folder and `secrets.env` private to your account. |
| `ports` | Moves a stopped model server’s record to `serve.json.stale-<time>`. If Windows cannot confirm whether the server is still running, Eva leaves the record in place. |
| `hidden-browser`, on a Mac | Ends a copy of your Chrome, Edge, Chromium or Brave that has no window and a data folder of its own, so that your browser opens again. It never ends a browser with a window or one that uses your profile. Only you can do this, on the computer where Eva runs: with **Fix** in Settings or with `eva doctor hidden-browser --fix`. An agent that runs this command for itself is refused. |
| `small-browser`, on a Mac | Gets [the browser of your agents](agent-workspaces.md#the-small-browser-on-a-mac) from Google, about 100 MB. In a terminal only when you name it: `eva doctor small-browser --fix`. |

Eva skips every other check and says why. A repair never changes sign-ins, keys, model servers, Docker, drivers or any other program.

### When `eva.toml` is broken

After each good start Eva keeps an owner-only copy of the file as `<EVA_HOME>/eva.toml.last-good`. If she cannot read `eva.toml` at the next start, she starts with that copy. The log, `GET /api/health` and a banner in the web interface say so. She does not change your file. Until it is repaired, the web interface, `eva settings` and `eva lanes` refuse to save settings into it, also when the file is empty. Without a copy Eva stops at the start and names the line with the mistake.

When you correct the file by hand, Eva still runs with the other settings until she starts again. The banner and the `settings-file` row under Health checks then give the command: `eva service restart`.

If Eva starts with settings that no longer name any model, she keeps the settings from before as `<EVA_HOME>/eva.toml.last-good-with-models` and says so in the log.

### Asking Eva about herself

In chat, Eva can look at these checks, at whether each model answers, and at her main settings, so she can explain a problem and its next step. Keys, passwords, the addresses of model servers and the name of a Google project are left out, because the model that reads the answer can run at another company. She can propose a repair from the table above. It always shows an approval card, also when an agent has full access. Routines that run unattended and read-only backup models cannot repair anything.

For storage locations and what can leave your computer, see [Privacy and security](privacy-and-security.md).

## Not yet

- **Picking a project folder for a daemon agent in the web interface**: today a daemon agent uses `<EVA_HOME>/workspaces/<agent-id>` unless you set `[agents.<id>].workspace` in `<EVA_HOME>/eva.toml`; there is no folder picker in the web interface yet.
