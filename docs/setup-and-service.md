# Setup and service

`eva setup` turns a built or unpacked Eva binary into a ready-to-use local service with owner-only permissions, a generated sign-in token, and an optional per-user start-up unit. Every action is planned first so you can inspect it before anything changes.

## Try Eva without installing it

Keep the programs from the same download together. Use a separate terminal window from any other foreground Eva. From the unpacked folder, run `./bin/eva try` on macOS or Linux, or `.\bin\eva.exe try` in Windows PowerShell. If Eva is already on your path, `eva try` runs the matching installed programs with fresh trial data.

Eva opens the real web interface on a free port at `127.0.0.1`, with a link that signs in one browser. Press **Connect this browser**. Leave the terminal open. The link works once, within 10 minutes. Eva keeps the trial sign-in in page memory, so after a reload or a sign-out press **Enter** in that terminal for a new link. Your regular Eva sign-in stays separate.

Without the link, choose **Sign in with trial file** and select `secrets.env` at the **Trial sign-in file** path in that terminal. On a Mac, press **Command+Shift+G** in the file chooser to paste the path. The browser checks that the file belongs to this trial before it uses its token. The file stays on this computer. Keep it private.

- **Choose your own browser** with `eva try --no-open`. It prints the link instead. Open it, for example in a private window.
- **Copy the token** with `eva try --copy-token` if you are at the computer and want to use the clipboard. Clipboard history and sync can keep a copy. Clear them after pasting. Eva never prints the token.
- **Stop the trial** with **Ctrl+C** in that terminal. Close the browser tab when done. You can leave any other Eva running.

**Try a project.** On Windows, macOS and Linux, each launch creates a separate temporary home and prints a work folder inside it. Put a practice project in that folder, then add it under **Projects**. The browser accepts paths inside the trial home. Use a disposable copy because approved tools can change files and run with your computer user's permissions.

**Explore before connecting a model.** In a new trial Chat, choose a project in the message box and select **Inspect project**. Eva checks the selected folder locally, identifies file types and may suggest a test command. It flags partial scans and leaves the command for you to review. With no project selected, **Run offline checks** exercises the file tools and folder memory in temporary folders. Neither action sends a message or calls a model. Choose **Connect a model** for a conversation.

If you already have accounts in this Eva, select one in Chat. With no configured model, Eva Native lets you draft a message and keeps **Send** off. Use **Connect a model**, then **Back to Chat** in the same tab to return to your folder and draft. Review the account before sending. A command-line agent may use its own sign-in and billing.

**What stays separate.** A trial starts at Safe with no selected model. It does not import your normal Eva projects, model accounts, plugin settings or conversations. It registers no startup service and leaves your normal configuration and PATH unchanged. On Windows, choose a private local temporary folder because the trial inherits its permissions.

If a launcher offers **Trial safety**, a change there applies to that whole trial. **Balanced** unlocks the other Work trust modes. Reopen Work and check the selected mode before starting. The browser can lower the safety level. A plain `eva level` command in another terminal normally targets your regular installation.

**Keep your work.** Stopping leaves the trial folder in place, including its private sign-in token and history under `data`. The next trial starts fresh. Temporary storage can be cleared, so save the project files you want to keep in a regular folder. Keep the token and data private.

For ongoing work, open your usual Eva installation or use the normal setup below. A regular installation reuses the same Eva data folder across launches, retaining its settings, saved project list, account connections, plugin permissions and conversations. Add the saved project folder there. Credentials you entered for a trial stay separate.

## What `eva setup` does step by step

Preview the plan without changing anything on disk:

```sh
eva setup --dry-run
```

Apply the plan (pass `--yes` to skip confirmation, or `--no-autostart` to leave out the start-up unit):

```sh
eva setup
```

`eva setup` plans and runs six steps in order:

1. **Data folder (`DataDir`)**: Creates the data folder if needed (`~/.eva-runtime` by default, or `EVA_HOME` when set) and tightens its permissions to owner-only (`mode 700` on Unix).
2. **Configuration file (`ConfigFile`)**: Writes a default loopback-only `<EVA_HOME>/eva.toml` with `chat_engine = "harness"` if one does not exist yet. If port `4310` is already in use, setup picks the next free loopback port automatically. If a healthy local model server is already running on loopback, setup offers it as the initial `[[lanes]]` entry. When another command wrote `eva.toml` first and Eva never ran in that folder, setup adds the port and `chat_engine` where they are missing and keeps the rest. An Eva that already ran keeps her file, and stays on `"classic"` until you switch with `eva settings set chat_engine harness`.
3. **Sign-in token (`AuthToken`)**: Generates a random sign-in token using the operating system's random number generator and writes `EVA_API_BEARER_TOKEN=...` to `<EVA_HOME>/secrets.env` with owner-only permissions (`mode 600` on Unix). Existing tokens are kept.
4. **Start-up unit (`AutoStart`)**: Unless `--no-autostart` is passed, registers a per-user start-up unit pointing at `eva-d` and `EVA_HOME` so Eva starts automatically when you sign in.
5. **Local model scan (`LocalModelScan`)**: Scans loopback ports for a running OpenAI-compatible model server and records what it finds.
6. **Health checks (`DoctorCheck`)**: Runs `eva doctor` and reports anything that needs attention.

After successful interactive setup you can choose [optional batteries](commands.md#eva-batteries). Press Enter for **Manual** to leave them alone. **Balanced** includes SearXNG in local Docker and the Rust Firecrawl Local page reader when their prerequisites are available. **All** adds the other eligible downloads. The preview shows what can be installed and what Eva will skip. Neither choice changes your safety level.

```sh
eva setup --dry-run --batteries balanced
eva setup --yes --batteries balanced
```

Use `--batteries manual` or `--batteries all` for the other choices. `--yes` alone leaves optional tools alone. Setup skips the interactive battery question during recovery. Use `eva batteries` later to review the available tools.

Setup also sets the [safety level](safety.md#the-safety-level): how much Eva may do on this computer without asking. At a terminal it asks first, with the three levels explained in two lines each:

```text
How much may Eva do on this computer without asking?
  1. Safe — Eva asks first. (default)
     Workers plan, then wait for your go-ahead; they edit only the project's work copy
     and run only its checks. Nothing is deleted, pushed or installed without you.
  2. Balanced — Eva works, and stops at risky steps.
     Workers edit files and run commands in the work copy without asking. A run stops
     and asks at risky steps: deleting outside it, force-pushing, installing, admin.
  3. Turbo — Workers can change or delete files without asking.
     Workers can run any command as you. Use only a spare machine or a container.
     Work sessions and Chat still follow their own approval rules.
You can change this later with `eva level`.
Choose 1, 2 or 3 [1]:
```

The plan then shows the chosen level (`Safety level: Safe — Eva asks first.`). For scripts, pass `--level safe|balanced|turbo`. With `--yes` and no `--level`, setup keeps the level already chosen on this computer, or Safe when none was ever chosen. Choosing Turbo asks you to type `turbo`; `eva setup --yes --level turbo` is refused: finish setup at a lower level, then run `eva level turbo` at the computer. The level is saved in `<EVA_HOME>/work-level.json` and every change is recorded in `<EVA_HOME>/work-level-history.jsonl`.

## Setting up a server (`eva setup --server`)

When Eva runs on a computer you use from the browser on another computer, add `--server`:

```sh
eva setup --server
```

After the six steps and the safety level, setup then:

1. writes `[server].bind = "0.0.0.0:<port>"` to `<EVA_HOME>/eva.toml`, so Eva listens on every network address of this computer (the port already in `eva.toml`, or `--port <PORT>`); the other lines of the file, and on Unix its permissions, stay as they are;
2. restarts Eva through its start-up unit and waits until it answers, for about 30 seconds at most;
3. prints a one-time link for the browser on the other computer and waits for it, as `eva connect` does.

The plan shows this in a `Server:` line under the safety level before anything changes, together with what it means: anyone who can reach that port still needs the sign-in token or a one-time link, and plain `http://` on a home network is not encrypted. `eva setup --server --dry-run` changes nothing.

If another program or another copy of Eva already listens on the port, setup says so and changes nothing. When this install has no start-up unit (for example a new install with `--no-autostart`) setup writes the address, restarts nothing, and prints the command that starts Eva followed by `eva connect`. With `--json` no link is made; the document gets a `server` part instead. Running the command again on an install that exists keeps its `eva.toml`, token and start-up unit, and only changes the listening address, restarts Eva and prints a new link. [Run Eva on a server](server.md) has the walk-through.

## Where the sign-in token lives and how to copy it safely

The sign-in token is stored in `<EVA_HOME>/secrets.env` under the key `EVA_API_BEARER_TOKEN`, readable only by your user account (`mode 600` on Unix). `eva-d` reads this file at startup if `EVA_API_BEARER_TOKEN` is not already set in the environment.

`eva setup` never prints the token to your terminal. To check where it is stored:

```sh
eva setup token
```

`eva open` signs your browser in on this computer without it. To copy the token to your clipboard without showing it on screen:

```sh
eva setup token --copy
```

On Linux, `--copy` uses `wl-copy`, `xclip`, or `xsel`; on macOS, `pbcopy`; on Windows, `clip`.

## Starting with your computer

When `--no-autostart` is not passed, `eva setup` installs a per-user start-up unit for your operating system:

| Operating system | Start-up mechanism | Location / Name |
|---|---|---|
| Linux | `systemd --user` service | `~/.config/systemd/user/eva-d.service` |
| macOS | `launchd` user agent | `~/Library/LaunchAgents/dev.eva.daemon.plist` (`dev.eva.daemon`) |
| Windows | Task Scheduler (per-user at sign-in) | `EvaDaemon` |

The [Windows setup file](getting-started.md#on-windows-the-setup-file) needs no task: it adds the program beside the clock, `eva-tray.exe`, to the programs that start when you sign in, and that program starts Eva. `eva service status` names which of the two starts her.

The unit sets `EVA_HOME` to your data folder and launches `eva-d`. Once it is running, open the web interface with:

```sh
eva open
```

If you skipped autostart with `--no-autostart`, start `eva-d` directly in a terminal (with `EVA_HOME` set if you use a custom data folder) and then run `eva open` in another terminal.

## The Eva app on a Mac

The app is a window for the same service. It makes the same plan as `eva setup` and shows it as a page.

- **Window**: Eva's own pages, already signed in. Other links open in your browser. Closing the window leaves Eva running.
- **Menu bar**: Eva's state, what waits for you, **Open Eva**, **Pause notifications for an hour** and **Quit Eva**. Quitting also stops an `eva-d` that the app itself started. One that starts when you sign in goes on.
- **Permissions**: **Settings → This computer** shows each permission with its state now and one button. The first steps show the same list.

| Permission | What for | Whom macOS counts it to |
|---|---|---|
| Notifications | Something waits for you or is done | Eva |
| Start when you sign in | Routines and messages from your phone work without opening Eva first | `eva-d` in **Login Items** |
| Accessibility, only with [Computer Use](plugins.md#set-up-computer-use) | Bringing another app to the front | DSH Computer Use |

macOS asks by itself the first time Eva opens a folder such as Documents, or another computer in your network. Eva cannot press any of these questions for you, and she can only open the page of System Settings for something you once refused. A phone or another computer sees the states without buttons.

**Start when you sign in** writes the same start-up entry as `eva setup`. When you turn it on in Settings, it counts from your next sign-in. From the disk image Eva refuses it, because macOS would not find her there after a restart.

## Managing the background service (`eva service`)

Use `eva service` to inspect or control the background service for your current `EVA_HOME`:

```sh
eva service status
eva service start
eva service stop
eva service restart
eva service logs [-n 50] [-f]
```

`stop` and `restart` also work for an Eva that `eva open --start` or the menu of `eva` started, without a start-up unit. She goes on when you close that terminal. An `eva-d` that you started by hand ends with Ctrl+C in its own terminal.

## Installing next to an Eva that already runs on this computer

You can run a second copy of Eva on the same computer without disturbing the existing one. Point `EVA_HOME` at a separate data folder and pass `--no-autostart` so setup does not register a start-up unit:

```sh
EVA_HOME=/home/user/eva-second eva setup --dry-run --no-autostart
```

When another Eva is already using port `4310`, `eva setup --dry-run --no-autostart` prints:

```text
Setup plan (dry run — no changes will be made):
1. [will do]      The data folder at /home/user/eva-second will be tightened so it is private to you (mode 700).
2. [will do]      Port 4310 is in use, so Eva will listen on 4311. Eva will write her settings to /home/user/eva-second/eva.toml (listening on 127.0.0.1:4311) with the model server found here (llama.cpp server: Qwen3.5-9B).
3. [will do]      Eva will create a random sign-in token at /home/user/eva-second/secrets.env, private to you (mode 600).
4. [left out]     Starting Eva with this computer was not requested (--no-autostart).
5. [note]         Eva will use the model server found on this computer: llama.cpp server (Qwen3.5-9B at http://127.0.0.1:8081/v1).
6. [will do]      Eva will check this computer and say what needs attention.
```

What happens step by step:

- **A different port**: When creating a new `eva.toml`, if port `4310` is already in use, `eva setup` picks the next free loopback port (searching through `4330`) and writes it into the new `eva.toml`. If an existing `eva.toml` is kept and its port is in use, setup warns instead of changing the file.
- **Starting the daemon by hand**: Because `--no-autostart` skips the start-up unit, start the second copy in a terminal with its own `EVA_HOME`:

  ```sh
  EVA_HOME=/home/user/eva-second eva-d
  ```

  Then open it in another terminal with `EVA_HOME=/home/user/eva-second eva open`. (If you omit `--no-autostart` and the default start-up unit already belongs to another `EVA_HOME`, `eva setup` leaves the existing unit alone and installs a separate unit named after the new data folder.)
- **What `eva service` reports**: `eva service status` checks `/api/health` on the configured address and compares the running daemon's `data_dir` with your `EVA_HOME`, and checks who owns the start-up unit. When the other copy is answering on that port or owns the start-up unit, it prints:

  ```text
  Another copy of Eva is running on this computer with a different data folder (answering at http://127.0.0.1:4310/app/).
  Other folder:   /home/user/.eva-runtime
  Starts at login: no (existing start-up unit belongs to a different data folder)
  Data folder:    /home/user/eva-second
  ```

  `eva service stop` and `eva service restart` refuse to stop another copy's start-up unit, and `eva setup remove` leaves it untouched.

## Removing Eva

Preview what removal will touch without changing anything:

```sh
eva setup remove --dry-run
```

Remove Eva's start-up unit while keeping your data folder, configuration, database, and sign-in token:

```sh
eva setup remove
```

To also delete `<EVA_HOME>` (your configuration, chat database, and sign-in token), pass `--delete-data`. Eva asks for a second, explicit confirmation before removing your data folder:

```sh
eva setup remove --delete-data
```
