# Who does the work

When you ask Eva for a bigger piece of work, such as a change in a code folder, she does not do it inside the chat. She starts a **run**: an agent (a coding tool such as Claude Code, Codex, Microsoft FreeHand, Antigravity, or Pi) does the work on your server through the Workbench (`wb`), in its own copy of the folder, and your project's checks decide whether it passed.

The **run route** decides which agent does that work. You can see and change it while Eva runs, without a restart.

## Which folder a run works in

A run works in the folder your message names. When it names none, Eva uses your main project: `default_repo` under `[workbench]` in `eva.toml`. When you ask from a chat that belongs to a [project](projects.md), she uses that project's folder instead.

Some jobs belong to no project: a picture, a 3D scene, a quick experiment. Eva starts those in her **scratch folder** instead, so they do not leave files in your project, and says so in the chat. The scratch folder is `~/eva-scratch` unless you set another one, and Eva creates it the first time she needs it (initializing it as a valid Git repository if needed):

```toml
[workbench]
scratch_repo = "~/eva-scratch"
```

When you launch a run from the **Start run…** quick-run composer in Chat (or `POST /api/wb/launch`) with no project or folder selected, Eva automatically provisions a valid Git scratch workspace at `<EVA_HOME>/workspaces/scratch` (with local repo author config and an initial empty commit), so quick runs never fail due to a missing or non-Git directory.

Work on existing code never goes there by mistake: when a message reads like project work (it talks about a fix, a bug, tests, a branch, a source file and the like), Eva uses your main project (or the chat's project folder). In a chat that belongs to a project, a job that only looks like a one-off also stays in the project folder, because you chose that project. You can always ask for the scratch folder yourself ("do this in the scratch folder"), and a folder you name wins when it is one Eva may start runs in (see below). The files a job made there can be listed and sent to you the same way as files from any other job.

### Changing the folder or the agent before you approve

When a run waits for your approval in the web interface, its card shows two choices above **Approve**: **Folder** (the folders a run may start in, see below) and **Agent** (the agents installed on your server). Both start at what Eva picked, and the line under them says where the run will start and with which agent. Change either one, then approve: the run starts in that folder with that agent. The task, the workflow and everything else stay as the card showed them, and the decided card shows the folder and agent the run used.

- Eva checks your choice on the server first. A folder outside the list, an agent she does not know, or one that is not installed is refused in plain words; the card keeps waiting and nothing starts.
- Under **Antigravity only** the agent cannot be changed; the card says so.
- Each change is written to Eva's audit log (`approval_run_changed`), with the folder and agent before and after.
- Approving without changing anything works exactly as before, and so do the iPhone app, the older dashboard and the message bot, which do not offer these choices.

### The folders a run may start in

Eva starts a run only in your main project (`default_repo`), in the scratch folder, in a folder you list under `run_folders`, in the folder of a [project](projects.md) that is switched on, or in a folder inside one of those:

```toml
[workbench]
default_repo = "/home/user/demo-repo"
run_folders = ["/home/user/work", "~/experiments"]
```

- Each entry is a full path, or one that starts with `~/`. Any other entry is not used, and Eva says so in her log when she starts.
- Both sides are compared as real paths: links and `..` are followed first. A link inside an allowed folder that points somewhere else does not count as inside it.
- `default_repo = "."` means the folder Eva was started in.
- A service often starts in the home folder or at the root of the disk. When the default folder or the scratch folder is one of those, a run may start in that folder itself but not in a folder inside it: list that folder under `run_folders`. A listed folder always covers what is inside it, even the home folder, because listing it is your choice.
- The list is empty unless you fill it. Eva reads it when she starts, so restart her after a change.
- Project folders need no setting: adding a project, or switching it on, makes its folder a run folder at once, together with what is inside it. A switched-off or removed project's folder is not one. The same link and `..` rule applies, so a link inside a project folder that points somewhere else does not count.

The rule is the same wherever a run is started: from chat, the message bot, a recording, the "New run" form in the web interface, the older dashboard, the API, and a swarm. For any other folder nothing is started, and Eva answers: "Eva starts runs only in her default folder, the scratch folder, the folders of projects that are switched on, and the folders listed under `[workbench] run_folders` in eva.toml. Add /home/user/other to that list and restart Eva, or add it as a project." A run asked for in a chat whose project is switched off is not started in that project's folder; Eva says the project is switched off and that you can switch it on or name another folder. Factories are not part of this rule: a factory keeps the folder you gave it when you made it.

## The two routes

- **Default** ("Eva chooses"): Eva picks the agent for each run from the ones installed on your server. If your message names an agent that is installed, she uses it. Otherwise she uses her **first pick** (see below). If you ask for an agent that is not installed, she uses her first pick and says so in the chat.
- **Antigravity only** (`agy-only`): every run uses the Antigravity command line (`agy`) on your server, with your own Gemini subscription. Eva runs the unmodified `agy` program with the task, the same way you would run it yourself. Nothing falls back to another provider: when `agy` is not installed, Eva does not start the run and says why, and nothing else is launched.

Under **Default**, one message can still ask for Antigravity only for its own run ("use only Antigravity for this"). The other way round is not possible: once you choose **Antigravity only**, nothing in a message, and nothing the model decides, can switch it back to **Default**. Only you can, in one of the places listed below.

## Eva's first pick

Under **Default**, the first pick is the agent Eva uses when your message does not name one. It starts as `default_profile` under `[workbench]` in Eva's settings file (`<EVA_HOME>/eva.toml`); when the file names none, it is `omp-gemini` (Gemini on Vertex).

You can choose another first pick among the agents installed on your server. Eva refuses an agent she does not know, or one that is not installed; nothing is changed then. "Go back to the settings file" forgets your choice. Under **Antigravity only** your first pick is kept, but not used until you switch back to **Default**.

## Where to change it

All four change the same setting, and the change counts from the next run:

- **Web interface**: Settings, "Who does the work for new runs" (see [Web interface](web.md)).
- **iPhone app**: the "Who does the work" screen.
- **Command line, `eva`**: on the computer Eva runs on (see [Commands](commands.md#eva-route)).

  ```sh
  eva route                          # show the route, Eva's first pick, and the agents installed
  eva route default
  eva route agy-only
  eva route --first-pick claude-cli
  eva route --first-pick file        # back to the settings file's first pick
  ```

- **Command line, `wb`**: `wb route`, with the same words (`wb route agy-only`, `wb route --first-pick codex-cli`, and so on).

A command that Eva or one of her workers started can show the route but cannot change it: changing who does the work needs a person at the computer. Every change is written to Eva's audit log.

## When a run finishes

When a run that Eva started ends successfully, she tells you once: a short message in the chat you asked from, and the same text on the message bot when Telegram is set up. It says that the job finished, what it was, in which folder, how long it took, and whether its checks passed. A run that ended without any check having run says "finished, not checked". The message ends with where to look (the Runs view shows what the run did) and the run id. Runs you start yourself with `wb`, and runs that fail (those already raise their own card), get no such message.

The message is sent on the Workbench watcher schedule (`[workbench].poll_interval_secs`), once per run, also across restarts. Runs started before you updated Eva, or more than seven days ago, are not announced. A run that goes on in a new process after `wb resume` or `wb approve` is still the same job: Eva remembers each job's run id once she has seen it.

When Telegram is set up and the finished job made pictures (png, jpg, jpeg or webp files of up to 10 MB in its folder that changed while it ran), Eva also asks once whether to send them: one card that names up to four of them, newest first, with their sizes. On Telegram its buttons say "Send them here" and "No thanks". Only when you say yes does she send them, as photos, to you on Telegram; before that she checks each picture again (one that is gone or changed is left out and named). Pictures in private folders and files whose names look like keys or passwords are never offered.

## When the last check holds a run back

When the check just before delivery finds a possible secret or hidden character, the run is held back and Eva raises a card. When wb says the run's finished work can be checked again (`can_recheck` in `wb status <id> --json`), the card has the action **Check again and deliver**. Approving it runs `wb resume <id> --approve --recheck --bg` on the server: the checks run again on the finished work, without building again, and the work is delivered when they pass. If the finding is still there, the run is held back again and nothing is delivered. Eva keeps following the run, so its finished notice still comes. **Dismiss** only files the card. With an older wb, or a run held back for another reason, the card stays as before: its buttons only file it, because resuming such a run would build again.

## Asking about a job and getting its files

In a chat, Eva can look up the jobs she started herself and tell you how they went: still running, finished, or failed or stopped; whether the checks ran; how long it took; the folder and the run id. For a finished job she also lists the files it added or changed in its folder (files that changed while the job ran, newest first, with their sizes). She leaves out hidden folders, `.git`, `target`, `node_modules`, `__pycache__`, folders named in `[runs] private_folders` and files whose names look like keys or passwords. In a very large folder she looks at a bounded part (shallow folders first) and says so. She only reports on jobs she started in the last seven days; a job that `wb` no longer lists is named as such.

She can also deliver one of those files, or a file in her chat workspace, `<EVA_HOME>/blender-workspace`, or `<EVA_HOME>/artifacts`, directly in Web Chat — and send it on Telegram when Telegram is configured. In Web Chat, `send_file` (and the `eva_send_file` MCP tool, plus automatic detection of newly rendered images) validates the file through Eva's safe artifact rules and displays images inline with zoom lightbox and download links via `GET /api/files/artifact?path=...`, even when Telegram is not set up. When Telegram is configured, sending on Telegram asks you first, at every safety level, with a card that names the file, its size and where it goes ("Send lamp.glb (1.2 MB) to you on Telegram"); if you say no or nobody answers, nothing is sent to Telegram (you can also choose **Allow for this chat** on repeated `send_file` cards in one thread). She never sends from any other folder, never follows a link out of the folder, and refuses files over 45 MB on Telegram (25 MiB cap on `/api/files/artifact`), files in private folders, files with secret-looking names (`.env*`, `*.pem`, `*.key`, `*.p12`, `id_rsa*`, `id_ed25519*`, `secrets.*`, `credentials*`, `*.kdbx`) and text files in which she finds something that looks like a secret. Pictures up to 10 MB arrive as photos on Telegram, everything else as a document. Each sent file is written to Eva's audit log (name, size and run id, no folder path). The file always goes to you, the owner; messages to other people still go through drafts and your approval.

## Sign-ins stay with each tool

Eva never reads Antigravity's, FreeHand's, or Gemini's sign-in files, and never copies, stores or passes on your subscription sign-in. Antigravity uses the sign-in you made in Antigravity itself; Eva only starts the `agy` program with a task. The same holds for FreeHand, Claude Code, Codex, OMP, and Pi: each one keeps its own sign-in (see [Privacy and security](privacy-and-security.md)).

The run route decides who runs background Workbench jobs. In Chat, you can use Eva's own model lanes (`Eva Native`, configured in [Models and lanes](models-and-lanes.md)) or explicitly switch the Chat composer to any connected agent installed on the server (FreeHand, OMP, Claude Code, Codex CLI, or Antigravity); each tool still uses its own local sign-in directly and never runs with permission-skip flags.
