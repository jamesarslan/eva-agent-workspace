# Who does the work

When you ask Eva for a bigger piece of work, such as a change in a code folder, she does not do it inside the chat. She starts a **run**: an agent (a coding tool such as Claude Code, Codex, Antigravity or Pi) does the work on your server through the Workbench (`wb`), in its own copy of the folder, and your project's checks decide whether it passed.

The **run route** decides which agent does that work. You can see and change it while Eva runs, without a restart.

## Which folder a run works in

A run works in the folder your message names. When it names none, Eva uses your main project: `default_repo` under `[workbench]` in `eva.toml`.

Some jobs belong to no project: a picture, a 3D scene, a quick experiment. Eva starts those in her **scratch folder** instead, so they do not leave files in your project, and says so in the chat. The scratch folder is `~/eva-scratch` unless you set another one, and Eva creates it the first time she needs it:

```toml
[workbench]
scratch_repo = "~/eva-scratch"
```

Work on existing code never goes there by mistake: when a message reads like project work (it talks about a fix, a bug, tests, a branch, a source file and the like), Eva uses your main project. You can always ask for the scratch folder yourself ("do this in the scratch folder"), and a folder you name always wins. The files a job made there can be listed and sent to you the same way as files from any other job.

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

She can also send you one of those files, or a file in her own chat workspace, on Telegram. She sends the file as it is: to get a picture of a 3D model, ask her to start a job that renders one, then ask for the picture. Every send asks you first, at every safety level, with a card that names the file, its size and where it goes ("Send lamp.glb (1.2 MB) to you on Telegram"); if you say no or nobody answers, nothing is sent. She never sends from any other folder, never follows a link out of the folder, and refuses files over 45 MB, files in private folders, files with secret-looking names (`.env*`, `*.pem`, `*.key`, `*.p12`, `id_rsa*`, `id_ed25519*`, `secrets.*`, `credentials*`, `*.kdbx`) and text files in which she finds something that looks like a secret. Pictures up to 10 MB arrive as photos, everything else as a document. When the message bot is not set up (switched off, no owner chat, or no bot token) she says so and tells you where the file is instead. Each sent file is written to Eva's audit log (name, size and run id, no folder path). The file always goes to you, the owner; messages to other people still go through drafts and your approval.

## Sign-ins stay with each tool

Eva never reads Antigravity's or Gemini's sign-in files, and never copies, stores or passes on your subscription sign-in. Antigravity uses the sign-in you made in Antigravity itself; Eva only starts the `agy` program with a task. The same holds for the other agents: each one keeps its own sign-in (see [Privacy and security](privacy-and-security.md)).

The run route only decides who does runs. The models Eva uses for chat are set apart, in [Models and lanes](models-and-lanes.md); chat never goes through Antigravity.
