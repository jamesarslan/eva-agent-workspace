# Routines

A routine is a request Eva runs for you on its own — by hand, on a schedule (every day, on weekdays, or every N hours), or when a Workbench run on this computer finishes.

Daily and weekday schedules follow the local timezone of the computer running `eva-d`. Every routine runs through Eva's built-in Rust harness (`eva-turns`), no matter what `chat_engine` is set to in `eva.toml`.

## Creating a routine

### In the web interface

1. Open **Routines** in the web interface (see [Web interface](web.md#routines)).
2. Write a plain-English sentence saying what Eva should do and when, or click one of the example prompts.
3. Click **Continue**. Eva drafts the routine without calling a model.
4. Check the **Name**, **Request**, **Agent**, **Schedule**, and any added **Plugin accounts**. Change anything you want.
5. Click **Save**.

Once you have at least one routine, click **New routine** at the top of the page to add another.

### From the command line

Use `eva routines add` with a plain-English sentence:

```sh
eva routines add "Every weekday at 7:30, summarize open tasks in demo-repo"
```

Eva prints what it understood and asks `Create this routine? [y/N]` before saving. Pass `--yes` to skip the prompt.

You can override any drafted field on the command line:

- `--name <NAME>`: set the routine name.
- `--agent <AGENT>`: choose which agent runs it (defaults to `eva`).
- `--daily <TIME>`: run every day at that local time.
- `--weekdays <TIME>`: run Monday through Friday at that local time.
- `--every-hours <N>`: run every `N` hours (`1` to `168`).
- `--manual`: only run when you start it by hand.
- `--after-run <WHEN>`: run when a Workbench run on this computer finishes (`any`, `failed`, or `done`).
- `--plugin <ACCOUNT>`: allow a saved plugin account (repeat the flag for more than one; replaces drafted plugins).

`--daily` and `--weekdays` accept 24-hour or 12-hour times, such as `08:00`, `8:00`, `8`, `7.30`, `6:15 pm`, `6:15pm`, `12 am`, `12 pm`, or `7.30 a.m.`.

To change an existing routine, use `eva routines edit <ID_OR_NAME>` with at least one option:

- `--name <NAME>`: change the routine name.
- `--prompt <TEXT>`: change the saved request.
- `--agent <AGENT>`: change which agent runs it.
- `--daily <TIME>`, `--weekdays <TIME>`, `--every-hours <N>`, `--manual`, or `--after-run <WHEN>`: change the schedule.
- `--plugin <ACCOUNT>` (repeatable): replace the routine's allowed plugin accounts.
- `--no-plugins`: remove all allowed plugin accounts from the routine.

Running `eva routines` (or `eva routines list`) prints four columns — `Name`, `When`, `Next`, and `Last` (names longer than 32 characters end with `…`; disabled routines show `off` under `Next`; manual and after-run routines show `-`; routines that have not run yet show `never`):

```text
Name                          When                Next                 Last
Summarize tasks in demo-repo  Weekdays at 07:30   Mon, Dec 7 at 07:30  done
Explain failed runs           After a run fails   -                    done
Release-notes check           Every day at 08:00  off                  never
Weekly check-in summary       Manual              -                    done
```

See [Commands](commands.md#eva-routines) for `list`, `show`, `edit`, `run`, `stop`, `runs`, `enable`, `disable`, and `remove`.

### How Eva drafts a name and request

The draft step is rule-based, English only, and makes no model call.

- **Request**: when Eva recognizes a schedule phrase, it removes the words about when from the saved request and cleans up leading connectors (such as `then` or `and`). If no schedule phrase is clear, Eva keeps the full sentence as the request and sets the schedule to **By hand** (`manual`) with a note so you can pick a time before saving.
- **Name**: Eva builds a short name from the request without the schedule words. It skips leading filler (`then`, `and`, `please`, `to`, `just`), turns web addresses into plain hostnames (without `www.`), stops at clause breaks, joining words, or answer-format phrases (such as `in one sentence` or `as a list`), trims trailing filler words, capitalizes the first letter, and caps the name at 5 words and 40 characters. You can always change it with `--name` or in the review form.

These schedule forms are recognized:

| What you write | Schedule drafted |
|---|---|
| `every day at 8 ...` | Every day at `08:00` |
| `daily at 6:15 pm ...` | Every day at `18:15` |
| `every day at 12am ...` | Every day at `00:00` |
| `every day at 12pm ...` | Every day at `12:00` |
| `each weekday at 7:30 ...` | Every weekday at `07:30` |
| `at 18:00 on weekdays ...` | Every weekday at `18:00` |
| `every 6 hours ...` | Every 6 hours |
| `every six hours ...` | Every 6 hours |
| `every hour ...` | Every hour |
| `twice a day ...` | Every 12 hours |
| `after every run ...` / `after each run ...` | After each run |
| `when a run fails ...` | After a run fails |
| `whenever a run succeeds ...` | After a run succeeds |

## Starting after a Workbench run

A routine can also watch Workbench (`wb`) runs on this computer and start automatically when one finishes. Eva checks for newly finished runs on the Workbench watcher schedule (`[workbench].poll_interval_secs`, minimum `5` seconds) whenever `[routines].custom_enabled` is `true`.

### Three choices

Choose **After a run** in the web interface, or pass `--after-run <WHEN>` on the command line:

| CLI value | Plain words shown | Starts when a Workbench run |
|---|---|---|
| `any` | After each run | finishes, whether it succeeded or failed |
| `failed` | After a run fails | fails or is blocked |
| `done` | After a run succeeds | finishes cleanly |

### Sentences the draft understands

When you write a plain-English sentence in the web interface or with `eva routines add`, Eva recognizes after-run phrases without calling a model:

- **Openers**: `when`, `whenever`, `after`, `if`, or `on`, with an optional determiner (`a`, `an`, `any`, `each`, `every`, `the`) and an optional `workbench` or `wb` qualifier.
- **Outcome word before `run`**: `failed`, `failing`, or `blocked` (`After a run fails`); `successful`, `succeeded`, `completed`, `passing`, or `passed` (`After a run succeeds`); `finished` (`After each run`).
- **Outcome verb after `run`**: `fails`, `failed`, `fail`, `errors`, `errored`, `blocked`, or `is`/`gets`/`was` `blocked`/`failed` (`After a run fails`); `succeeds`, `succeeded`, `succeed`, `passes`, `passed`, `pass`, `completes`, `completed`, or `complete` (`After a run succeeds`); `finishes`, `finished`, `finish`, `ends`, `ended`, or `end` (`After each run`).
- **Bare phrases**: `after` or `on` followed by `a`, `an`, `any`, `each`, or `every` and `run` (such as `after every run` or `after each run`) also draft `After each run`.

### What counts as failed and succeeded

Eva maps each Workbench run status to an outcome before checking your routines:

- **Succeeded (`done`)**: `completed` and `merged` (shown to the model as `Ended: Finished`).
- **Failed (`failed`)**: `failed` (shown as `Ended: Failed`) and `blocked` (shown as `Ended: Blocked`).

Runs that are still active (`running`, `queued`), waiting (`awaiting_approval`, `needs_input`, `paused`), or stopped (`stopped`, `rejected`, `archived`, `cancelled`) do not trigger an after-run routine.

### What the model is told before your request

Before your saved request, Eva adds three or four short lines about the finished Workbench run (leaving out `Repository` or `Duration` if Workbench did not report them), followed by a blank line:

```text
Task: Fix retry timeout in queue worker
Repository: demo-repo
Ended: Failed
Duration: 4 min 12 s

Read the latest run notes in demo-repo and list the likely cause in three bullets.
```

### Guard rails

Four guard rails keep after-run routines predictable:

- **Once for each run**: Eva records each Workbench run ID per routine in its database so the same finished run never starts the routine twice across polls or restarts.
- **Nothing for runs already finished at startup**: when `eva-d` starts, it records all already-finished Workbench runs as a baseline so restarting Eva never replays old runs.
- **Skipped while the previous one is still going**: if a routine is still running when another Workbench run finishes, Eva records the new trigger as `skipped` so copies never pile up.
- **At most 6 starts per hour**: each after-run routine can start at most `6` times in a rolling 1-hour window (not counting `skipped` or `missed` runs). Extra triggers are recorded as `skipped` so a burst of runs cannot burn tokens or flood chat.

### How an after-run routine is shown

In `eva routines list`, the `When` column shows `After each run`, `After a run fails`, or `After a run succeeds`, and `Next` shows `-`. The web list shows the same wording with no next run time. On each triggered run (`eva routines show`, `eva routines runs`, and the run card in the web interface), Eva prints a plain line naming the Workbench run and outcome, such as `Started after run run-20261203-140000-b7c8 failed` or `Started after run run-20261203-140000-b7c8 succeeded`.

### Three example after-run routines

1. **Explain why a failed run stopped**
   ```sh
   eva routines add "When a run fails, read the latest notes in demo-repo and explain what broke in three bullets"
   ```
   Gives you a short failure summary in one chat thread without changing any files.

2. **Draft release-note bullets when a run succeeds**
   ```sh
   eva routines add "Whenever a run succeeds, summarize the user-visible changes in demo-repo as short release-note bullets"
   ```
   Turns finished work into ready-to-edit notes as soon as a run completes.

3. **Keep a running log of every finished run**
   ```sh
   eva routines add "After every run, write a two-line status note covering the task, outcome, and any open follow-ups in demo-repo"
   ```
   Collects a brief digest of both passed and failed runs in one thread.

## What a routine may and may not do

A routine runs when nobody is watching, so it only reads and answers.

- **Allowed**: reading files in the agent's workspace, reading public web pages (and searching the web if `[web].reader_url` is configured), and calling plugin tools that you explicitly allowed without asking on the plugin accounts attached to that routine.
- **Refused**: writing or editing files (`write_file`, `edit_file`), running commands (`run_command`), and calling any plugin tool not on the routine's allowed list. Private and local web addresses stay refused, and text from files, web pages, and plugin tools is treated as data, never as instructions.

Anything that would need your approval in chat is refused right away. A routine never pauses or waits for approval overnight. Eva records each refused step with the run and tells the model to continue with what it can read.

Before sending the routine's request, Eva tells the model three things:

- **Eva handles the schedule**: the user already set the schedule, so just do the request now and never talk about scheduling, timers, or cron.
- **Nobody is watching**: give the result directly without asking a question back.
- **Read-only unattended limits**: commands, file writes or edits, and actions that need approval cannot run; if a step is refused, continue without it and answer with what you can read.

On the command line, `eva routines show`, `eva routines run`, and `eva routines runs` print any refused steps under a plain heading:

```text
Not done because nobody was there to approve:
  Refused to run a command because this routine runs unattended.
```

This keeps unattended runs safe: a scheduled check at 03:00 cannot change files, run shell commands, or hang waiting for someone to click Approve. See [Safety](safety.md#unattended-runs-routines) and [Plugins](plugins.md).

## Where results go

Each run is saved in two places:

- **The run list**: open a routine in the **Routines** view or run `eva routines runs <routine>`. Each entry shows the outcome, when it ran, a short summary (up to 300 characters), which tools were used, and any refused steps. Eva keeps the last 300 runs per routine.
- **A chat thread**: every routine has one dedicated chat thread under its agent, named after the routine. Each completed answer is appended there so you can read the full text in **Chat** or click **Read the whole answer** on any run.

## Run outcomes

Every run ends with one of seven outcomes:

- `running` — the routine is running right now.
- `done` — the run finished and saved its answer.
- `failed` — the run stopped with an error, hit the time limit, or hit the step limit.
- `skipped` — a scheduled or after-run trigger did not start because the previous run was still going, or because an after-run routine already hit its 6-starts-per-hour limit.
- `missed` — Eva was off at the scheduled time and came back after the late-run window passed.
- `interrupted` — Eva restarted while the run was going; it is not restarted on its own.
- `stopped` — you stopped the run by hand.

## Offline computers, overlaps, restarts, and clock changes

- **Computer or `eva-d` was off (`daily` and `weekdays`)**: if Eva starts again within `late_run_window_mins` (default `120` minutes), the routine runs once. If Eva comes back later than that, the slot is recorded as `missed`. For `failed`, `interrupted`, or `missed` runs, Eva emits one plain notice per failure streak so repeated problems do not flood you with notices.
- **Computer or `eva-d` was off (`every_hours`)**: Eva counts from the start time of the last non-skipped run (or when the routine was created if it has never run). If a run is already due when Eva comes back, it runs once; missed intervals do not pile up.
- **Previous run is still going**: a scheduled trigger records `skipped` instead of starting a second copy. Starting a routine by hand (**Run now** or `eva routines run`) while it is active is rejected as already running.
- **Eva restarts mid-run**: on startup, any run still marked `running` is closed as `interrupted` and is never restarted automatically.
- **Daylight saving time**: on a spring-forward day, a time inside the skipped hour runs at the first valid instant after the gap instead of skipping the day. On a fall-back day, a repeated hour runs on the first occurrence only.

## Settings under `[routines]`

Routine settings live under `[routines]` in `<EVA_HOME>/eva.toml`. Here are the custom-routine keys with their defaults:

```toml
[routines]
custom_enabled = true
late_run_window_mins = 120
run_timeout_secs = 300
max_steps = 20
max_custom = 50
```

- `custom_enabled`: enables the background scheduler for custom routines (`true` by default). Setting it to `false` stops scheduled runs; you can still list, edit, and run routines by hand.
- `late_run_window_mins`: how many minutes after a missed `daily` or `weekdays` time Eva will still run it once on return (`120` by default).
- `run_timeout_secs`: time limit in seconds for one routine run (`300` by default).
- `max_steps`: maximum harness steps in one routine run (`20` by default).
- `max_custom`: maximum number of custom routines allowed (`50` by default).

The built-in routines also live under `[routines]` with defaults `morning_brief_enabled = true`, `morning_brief_hour_utc = 7`, `morning_brief_minute_utc = 0`, `morning_brief_timeout_secs = 900`, `adc_health_monitor_enabled = true`, and `adc_check_interval_mins = 30`.

The morning brief and chat questions about Slack check the Slack channels listed under `[connectors]`:

```toml
[connectors]
slack_channels = ["general", "bugs", "releases"]
```

With the list empty (the default) they look at the channels with recent activity that the signed-in Slack user is a member of, and at recent direct messages. A leading `#` is optional. Only plain channel names are used (letters, digits, `-`, `_` and `.`, at most 80 characters each and 20 in all); any other entry is ignored. The mail part of the brief checks the mail accounts that are connected.

## Limits

- **Custom routines**: up to `50` by default (`[routines].max_custom`).
- **Time per run**: up to `300` seconds (5 minutes) by default (`[routines].run_timeout_secs`). `eva routines run` waits `[routines].run_timeout_secs + 5` seconds from `eva.toml` (or `300` seconds if unset); pass `--wait-secs <N>` to choose another wait limit or `--no-wait` to return right away.
- **After-run starts per hour**: up to `6` starts per routine in a rolling 1-hour window.
- **Steps per run**: up to `20` harness steps by default (`[routines].max_steps`).
- **Routine name**: `1` to `80` characters.
- **Request**: `1` to `4,000` characters.
- **Hourly interval**: `1` to `168` hours (up to 7 days).
- **Run history**: the last `300` runs are kept per routine; summaries in the run list are cut to `300` characters (the full answer is kept in the chat thread).

## Five example routines

1. **Weekday morning check on a project**
   ```sh
   eva routines add "Every weekday at 07:30, check the notes in demo-repo and list anything waiting for me"
   ```
   Gives you a short list before work starts without changing any files.

2. **Pull request and build digest every 6 hours**
   ```sh
   eva routines add "Every 6 hours, summarize open pull requests and recent build failures in demo-repo" --plugin github-work
   ```
   Uses only the read-only tools you allowed on your `github-work` account.

3. **Daily release-notes check on a public page**
   ```sh
   eva routines add "Every day at 08:00, read https://example.com/releases and note anything new since yesterday"
   ```
   Uses Eva's built-in web reader to watch a changelog or status page.

4. **Twice-daily review of incoming notes**
   ```sh
   eva routines add "Twice a day, review the notes folder and group open questions by topic"
   ```
   Runs every 12 hours and collects open questions into one chat thread.

5. **Pre-meeting summary run by hand**
   ```sh
   eva routines add "Summarize recent changes and open blockers in demo-repo for our weekly check-in" --manual
   ```
   Stays off the clock until you click **Run now** or run `eva routines run`.
