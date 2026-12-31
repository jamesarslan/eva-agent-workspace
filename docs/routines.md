# Routines

A routine is a request Eva runs for you on its own — by hand, on a schedule (every day, on weekdays, on chosen days of the week or the month, every few weeks, once on a date, or every N hours), after another routine, when a web page or a folder changes, or when a Workbench run on this computer finishes.

Schedules with a time of day follow the local timezone of the computer running `eva-d`. Every routine runs through Eva's built-in Rust harness (`eva-turns`), no matter what `chat_engine` is set to in `eva.toml`.

A routine is answered by the model that you chose for its agent, then by the agent’s backup models, and by no other. This works for a model from the [model order](models-and-lanes.md), a saved API account and a [ChatGPT plan](agent-sign-ins.md#a-chatgpt-plan-in-eva-native). When none of them is available, the run fails and says so. When the agent has no model of its own, or uses another program such as OMP, the routine takes Eva’s usual model order.

## Draft replies from connected apps

In **Routines → Use a template**, choose **Replies for review**. Select the assistant,
the model and the accounts it may read. Check the account's read permissions under
**Connections**. Save paused to finish the setup later. The starting schedule checks
the past two hours every two hours. If you change the interval, edit the request to match.

The briefing asks for unanswered mentions and direct messages, with sources and
draft replies. Each run starts without the previous answer, shared notes or files.
It uses the assistant's instructions and sends selected app results to its answering
model. It can only call permitted read tools on the selected accounts. It cannot
send messages, browse sites, delegate, write to memory or deliver to a phone chat.
Use a trusted account whose tools describe their behavior accurately. An unavailable
account or a run without a successful app read produces an error.

Open **Today → Routine results** to read the conversation for a recent briefing
or review a failed run. Check the original thread before using a draft. The assistant
can miss a reply or misread a correction. The app restriction stays on this routine
when you edit it. Use a separate routine for work that needs other tools.

## Creating a routine

### In Chat

On the computer running Eva, type a request in the main Chat box and press Send.

> Use free web search to summarize the world news for me every morning.

For a recurring request like this, Eva offers **Existing agent** and **New agent**. She compares your words with agent names, roles and routine titles on this computer. If one agent matches best, she selects it for review. If a similar routine appears, **View existing routine** opens it so you can check whether it already does the job.

If Muse suggests an agent but misses a routine, Eva points out a single active routine on the same schedule. Two different tasks can run at the same time. **Review schedule** checks the selected agent and lists all active routines with the same repeat setting and time. Open an existing routine to check its instructions or choose **Schedule another** to keep both.

When a local Muse Glimmer model is available, try a follow-up such as “Do that every morning at 8.” Muse can suggest a specialist for the topic, including a name for a new one. **Use earlier request** copies the displayed message into Instructions. Check those words and the web search setting before saving. Routines start without the rest of the conversation.

![Local Muse suggests a news agent and offers to reuse an earlier request](images/local-schedule-advice.png)

The suggestion runs on this computer using an enabled, keyless Muse Glimmer lane for fast tasks. It needs a loopback server that supports the Glimmer template and structured text completions. Eva sends that server the draft, agent labels, routine titles and up to six recent messages from this chat, capped at 450 characters each. It skips messages with files or detected secrets. You can start editing immediately. If Muse is busy, unavailable or too slow, the regular choices remain. Suggestions never fall back to a hosted model.

Chat also checks for existing work when your saved mode is Freeform or Build.
For recurring requests the local adviser can compare up to twelve active routine titles
already visible from paired computers. **View paired routines** opens the Routines page.
Check the other computer’s status there. A suggestion cannot start, change or copy a job.
Plan mode keeps the draft as a request for a plan.

You can pick a different agent or name a new read-only one. Check the instructions, local time and Eva Native model, then press **Review schedule**. Only **Schedule** or **Create agent and schedule** saves the work. Your chat model and default models stay the same.

Choose **Send as chat** to continue the conversation. If a short English request doesn't open the editor, you can also find it in the **+** menu. For setups that need apps, sign-ins or a separate screen, send the request as chat to Eva Native.

> Set up an agent with its own screen that checks my mail and the news every weekday at 7:30 and writes me five lines.

Eva puts a card under its reply. It shows who does the work, when with the next three times, what the request says, which websites and connected apps it reads, in which browser it reads websites, and what is left for you, such as signing in once. Nothing exists until you press **Set it up**. Press **Change** first to edit any of it. A routine that uses a sign-in cannot search the web, so the pages it should read for the news stand among its websites. Afterwards the same card has the next steps: **Sign in** for the sites that need it, **Open Connections** for an app that is not connected yet, and **Run now**.

The steps belong to the agent and the routine, not to the card. The card, the agent's page and **Overview**, and the routine's row all show the same ones, for example "Setup not finished: sign in to mail.example.com." with the button that does it. You can do every step again at any time: **Sign in again**, **Check again** and **Try it once now**.

A routine that needs a sign-in or an app waits for it. If its agent is archived, the row says so instead. Its row says "Waits for the sign-in to mail.example.com" and no run is counted as missed. After the last step its schedule starts by itself. If one of its times passed while it waited, it runs once right away. **Run now** works before that too, except when it waits for your own Chrome: then it says what is missing. When a site asks for a sign-in again later, the step opens again. If the run failed because of it, the schedule waits again, and the message in the routine's chat has the **Sign in** button.

Ask Eva for what comes next as well: "can we test it now", "open the sign-in", "what is missing", "pause it" or "delete it". A test is a real run, and Eva gives you its whole answer. When other routines go on with the result, Eva waits up to five minutes for the last one and gives you what comes out at the end. In the chat of a routine, "it" is that routine. When Eva has read a page, a mail or a run's result in the same answer, it asks you before it does one of these. Deleting always asks.

To change a setup, press **Change in chat** on the card, on the agent's page or on the open routine. That opens the chat in which it was made, or a new chat with the agent when that one is gone. Write "make it 7:30 and add my calendar", and Eva prepares a change to the same agent and routine, never a second copy.

You can also ask for a change or a list in any other chat. A change arrives as a card too. The card shows the new text and, under **Until now**, the saved text it would replace. If someone edits the agent or routine before you press **Save the change**, Eva stops and shows the card again. Setup from Chat never gives an agent full access.

A routine cannot open your project folders, files on this computer or Git history. The one exception is a routine that [starts when a file arrives, changes or is deleted](#when-a-page-or-a-folder-changes): it gets the new files of that folder. For other work Eva offers a [Work session](work.md) instead.

Name a model and its level when you want a special one, such as "use Gemini 4 Neon high for this". Eva looks it up among the models that you have, and the card shows what it found. "Use the default model again" takes it back.

### A team that works by itself

Ask for several agents in one sentence:

> Create a small team: one agent that checks business opportunities every weekday, and one marketing research agent that looks at each opportunity it finds.

One card shows up to five agents: the job of each, when it works, who gets its result, its model, and what is left for you. **Set it up** makes all of them, or none when something goes wrong. To change the team, say what in the same chat, for example "let the scout start at 7:30 and add someone who writes the offer". Before you press the button Eva replaces the card. Afterwards it prepares a change to the same agents and routines.

The agent's page and the open routine show the team in one line, such as "Works in a team: Tender scout → Tender analyst → Offer writer".

### In the web interface

1. Open **Routines** in the web interface (see [Web interface](web.md#routines)).
2. Write a plain-English sentence saying what Eva should do and when, or click one of the example prompts.
3. Click **Continue**. Eva drafts the routine without calling a model.
4. Check the **Name**, **Request**, **Agent**, **Schedule** with its next three times, **Model**, any added **Plugin accounts**, and **Websites it may read**. Under the request, Eva says what the routine can and cannot do, for example that it has no folder of yours and cannot run commands. It is a warning when your request names a folder or asks for a command. You can still save. Change anything you want.
5. Click **Save**.

**Default model** is the model of the agent with its backups. For an agent without one it is the default for chats. If that does not answer, [the next model of the settings file takes over](models-and-lanes.md#what-answers-and-what-takes-over). To let one model answer alone, choose it in the menu. If it is not available, the run fails and says so. Eva Native runs every routine, so the menu lists only the models that it can use.

Once you have at least one routine, click **New routine** at the top of the page to add another.

### From the command line

Use `eva routines add` with a plain-English sentence:

```sh
eva routines add "Every weekday at 7:30, summarize open tasks in demo-repo"
```

Eva prints what it understood with the next three times and asks `Create this routine? [y/N]` before saving. Pass `--yes` to skip the prompt.

You can override any drafted field on the command line:

- `--name <NAME>`: set the routine name.
- `--agent <AGENT>`: choose which agent runs it (defaults to `eva`).
- `--daily <TIME>`: run every day at that local time.
- `--weekdays <TIME>`: run Monday through Friday at that local time.
- `--weekly "<DAYS> <TIME>"`: run on chosen days, such as `--weekly "mon,thu 09:00"`, or every few weeks, such as `--weekly "mon every 2 weeks 09:00"`.
- `--monthly "<DAYS> <TIME>"`: run on days of each month, such as `--monthly "first mon 09:00"`, `--monthly "1,15 09:00"` or `--monthly "last day 18:00"`.
- `--once "<DATE> <TIME>"`: run one time, such as `--once "2026-12-24 15:00"`.
- `--every-hours <N>`: run every `N` hours (`1` to `168`).
- `--manual`: only run when you start it by hand.
- `--after-run <WHEN>`: run when a Workbench run on this computer finishes (`any`, `failed`, or `done`).
- `--model <MODEL>`: let one model answer alone, by its ID or name in `eva models menu`. If it is not available, the run fails and says so.
- `--plugin <ACCOUNT>`: allow a saved plugin account (repeat the flag for more than one; replaces drafted plugins).
- `--site <HOST>`: let it open and read a website in the agent's own browser (repeat for up to 8; the agent needs a screen). To use your own Chrome instead, choose it on the routine's page.

These options accept 24-hour or 12-hour times, such as `08:00`, `8:00`, `8`, `7.30`, `6:15 pm`, `6:15pm`, `12 am`, `12 pm`, or `7.30 a.m.`. `--daily`, `--weekdays`, `--weekly` and `--monthly` also take several times of one day, such as `--daily "09:00,13:00,17:00"`.

To change an existing routine, use `eva routines edit <ID_OR_NAME>` with at least one option:

- `--name <NAME>`: change the routine name.
- `--prompt <TEXT>`: change the saved request.
- `--agent <AGENT>`: change which agent runs it.
- `--model <MODEL>`: change the model that answers. `--model default` goes back to the usual models of the agent.
- `--daily <TIME>`, `--weekdays <TIME>`, `--weekly "<DAYS> <TIME>"`, `--monthly "<DAYS> <TIME>"`, `--once "<DATE> <TIME>"`, `--every-hours <N>`, `--manual`, or `--after-run <WHEN>`: change the schedule.
- `--plugin <ACCOUNT>` (repeatable): replace the routine's allowed plugin accounts.
- `--no-plugins`: remove all allowed plugin accounts from the routine.
- `--site <HOST>` (repeatable): replace the websites it may read. `--no-sites` removes them. For a routine that reads in your own Chrome, add a website in Eva on that computer, not with this command.

Running `eva routines` (or `eva routines list`) prints four columns — `Name`, `When`, `Next`, and `Last` (names longer than 32 characters end with `…`; disabled routines show `off` under `Next`; manual and after-run routines show `-`; routines that have not run yet show `never`):

```text
Name                          When                    Next                 Last
Summarize tasks in demo-repo  Weekdays at 07:30       Mon, Dec 7 at 07:30  finished, not checked
Explain failed runs           After a Work run fails  -                    finished, not checked
Release-notes check           Every day at 08:00      off                  never
Weekly check-in summary       Manual                  -                    finished, not checked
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
| `each weekday at 7:30 ...` | Weekdays at `07:30` |
| `at 18:00 on weekdays ...` | Weekdays at `18:00` |
| `every morning ...` / `every evening ...` | Every day at `08:00` / `18:00` |
| `every Monday at 9 ...` | Every Monday at `09:00` |
| `on Mondays and Thursdays at 17:00 ...` | Every Monday and Thursday at `17:00` |
| `every week ...` | Every Monday at `08:00` |
| `every second week on Friday at 9 ...` / `every other Friday at 9 ...` | Every 2 weeks on Friday at `09:00` |
| `on the first Monday of each month at 9 ...` | On the first Monday of each month at `09:00` |
| `on the 1st and the 15th at 9 ...` | On the 1st and 15th of each month at `09:00` |
| `on the last day of the month ...` / `every last Friday ...` | On the last day, or the last Friday, of each month at `08:00` |
| `every month ...` / `monthly ...` | On the 1st of each month at `08:00` |
| `every day at 9 and 17 ...` | Every day at `09:00` and `17:00` |
| `every three hours between 9 and 18 ...` | Every day at `09:00`, `12:00`, `15:00` and `18:00` |
| `tomorrow at 3 pm ...` / `on Friday at 15:00 ...` | Once, on that date at `15:00` |
| `on 2026-12-24 at 9:00 ...` | Once on 2026-12-24 at `09:00` |
| `every 6 hours ...` | Every 6 hours |
| `every six hours ...` | Every 6 hours |
| `every hour ...` | Every hour |
| `twice a day ...` | Every 12 hours |
| `after every run ...` / `after each run ...` | After each Work run |
| `when a run fails ...` | After a Work run fails |
| `whenever a run succeeds ...` | After a Work run succeeds |

### Which times a schedule can have

Chat, the web interface and the terminal use the same schedules and the same words for them, and they show the next three times before you save. Only a single date can look different, because your browser writes it in its own way.

- **Days of the week**, each week or every 2 to 12 weeks. The weeks count from the first time the routine runs. Changing the time or the days keeps the same weeks, unless you name another starting date.
- **Days of the month**: dates such as the 1st and the 15th, the last day, or the first, second, third, fourth or last Monday, Tuesday and so on. In a month without a 29th, 30th or 31st, the last day stands for it.
- **Several times on one day**, up to 24. "Every three hours between 9 and 18" becomes 09:00, 12:00, 15:00 and 18:00.
- **Every N hours** counts from the last start, day and night, so its time of day can move. Use times of day when the hour matters.

**What cannot be kept is said.** For "every 90 minutes", "every Monday except holidays" or "on the first working day of the month" there is no schedule. Eva then names these words instead of choosing another schedule for you: the web interface sets the routine to **By hand** with a note, the terminal creates nothing, and in Chat Eva is told to say it. Such a rule is not hidden in the request either. When a model writes "if it is not the first Monday, do nothing" there, the setup is sent back to it.

## Starting after another routine

Choose **After another routine** under **Schedule**, or say it in Chat. When a run of the first routine ends with a result, the second one starts and is given that result. The run list says "Started with the result of Tender scout", and the list of routines shows the last hand-over.

- **Nothing new starts nothing.** A routine that others wait for is told how to say that there is nothing to hand on. A run that failed or was stopped hands on nothing either.
- **Once for each result.** A result starts the next routine at most one time, also after Eva was restarted. When that routine is still running, the result waits for it, for at most a day.
- **At most 6 starts per hour**, as for Workbench runs. A result above that is skipped, and the list says why.
- **No circles.** Eva refuses a routine that would start after itself, directly or through others.
- **Switching off a routine ends the chain there.** Results from that time are not kept for later.
- **The result is material, not an instruction.** It is marked as text from outside, and up to 12,000 characters of it are handed on. If the first routine was [private](safety.md#what-an-agent-can-send-out), because it read your files or websites with your sign-in or its agent may not use the internet, the next one is private too: no web search and no page reading.

## When a page or a folder changes

Eva can look at a public web page or a folder by itself, without a model, and start a routine only when something is new. Say "when example.com/tenders changes" or "when a file arrives or is deleted in ~/inbox" in Chat, or choose it under **Schedule**. The first look only remembers what is there. The list shows what was seen last, or why the last look failed.

- **A web page**: a public `https` page, every 3 hours unless you choose another number, and at most once an hour. Eva reads it like its [page reader](web-reading.md), with the same refusals of private addresses. It compares the text and leaves out lines that only hold a date, a time or a counter. The routine gets the new lines.
- **A folder**: a project folder or one inside it. If you name another folder of yours in Chat, the card says that setting it up also adds the folder to your projects. Eva looks about every 20 seconds and waits until a file is complete. Hidden files and unfinished downloads do not count, and neither does a file that a run of the routine itself took away. The routine gets the names of new, changed and deleted files, and the text of text files. Of a text file that was there before, it gets the new and changed lines. To tell them apart, Eva keeps a short mark for each line, not the text. Every run of such a routine is [private](safety.md#what-an-agent-can-send-out), also when you start it by hand: it has no web search and no page reading.

What changed is material as well, never an instruction. A change that comes while the routine is busy or waits for a sign-in is kept for the next start. The limit of 6 starts per hour applies here too.

## When a run proposes something

A run may find something that deserves more than a line in its answer. Then it can leave one proposal under that answer: a new agent with its own routine, or a task for a project folder. You get a notification, and the card in the routine's chat says which routine wrote it. Nothing exists until you press **Set it up**, or start the reviewed task in Work.

A run makes at most one proposal, and none while the last one of that routine still waits for you. A proposed agent can search the web and read public pages. It comes without websites, apps, sign-ins or a browser. Add those later in Chat if you want them.

## Starting after a Workbench run

A routine can also watch Workbench (`wb`) runs on this computer and start automatically when one finishes. Eva checks for newly finished runs on the Workbench watcher schedule (`[workbench].poll_interval_secs`, minimum `5` seconds) whenever `[routines].custom_enabled` is `true`.

### Three choices

Choose **After a Work run** in the web interface, or pass `--after-run <WHEN>` on the command line:

| CLI value | Plain words shown | Starts when a Workbench run |
|---|---|---|
| `any` | After each Work run | finishes, whether it succeeded or failed |
| `failed` | After a Work run fails | fails or is blocked |
| `done` | After a Work run succeeds | finishes cleanly |

### Sentences the draft understands

When you write a plain-English sentence in the web interface or with `eva routines add`, Eva recognizes after-run phrases without calling a model:

- **Openers**: `when`, `whenever`, `after`, `if`, or `on`, with an optional determiner (`a`, `an`, `any`, `each`, `every`, `the`) and an optional `workbench` or `wb` qualifier.
- **Outcome word before `run`**: `failed`, `failing`, or `blocked` (`After a Work run fails`); `successful`, `succeeded`, `completed`, `passing`, or `passed` (`After a Work run succeeds`); `finished` (`After each Work run`).
- **Outcome verb after `run`**: `fails`, `failed`, `fail`, `errors`, `errored`, `blocked`, or `is`/`gets`/`was` `blocked`/`failed` (`After a Work run fails`); `succeeds`, `succeeded`, `succeed`, `passes`, `passed`, `pass`, `completes`, `completed`, or `complete` (`After a Work run succeeds`); `finishes`, `finished`, `finish`, `ends`, `ended`, or `end` (`After each Work run`).
- **Bare phrases**: `after` or `on` followed by `a`, `an`, `any`, `each`, or `every` and `run` (such as `after every run` or `after each run`) also draft `After each Work run`.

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

In `eva routines list`, the `When` column shows `After each Work run`, `After a Work run fails`, or `After a Work run succeeds`, and `Next` shows `-`. The web list shows the same wording with no next run time. On each triggered run (`eva routines show`, `eva routines runs`, and the run card in the web interface), Eva prints a plain line naming the Workbench run and outcome, such as `Started after run run-20261203-140000-b7c8 failed` or `Started after run run-20261203-140000-b7c8 succeeded`.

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

- **Allowed**: reading files in the agent's workspace, searching the web and reading public pages when the agent may use the internet and the run is not [private](safety.md#what-an-agent-can-send-out), and calling the tools on [Allow](plugins.md#what-an-app-may-do) of the apps attached to that routine.
- **Allowed with a list**: opening and reading the websites named in **Websites it may read**, in the agent's own browser and with the sign-ins that browser keeps, or in [your own Chrome](plugins.md#routines-in-your-chrome) when you chose that for this routine. For a setup from Chat, a site you sign in to is always on this list, and `slack.com` brings `app.slack.com` with it. Only public `https` sites can be listed, up to 8. A page that sends the browser to a site outside the list is refused. When that is a sign-in page and the run could read nothing else, the run counts as failed and says which site needs a sign-in. A run in the agent's own browser waits up to 150 seconds if someone is using that screen, then says it was in use.
- **Refused**: clicking, typing or submitting anything on a page, writing or editing files (`write_file`, `edit_file`), running commands (`run_command`), calling any tool of an app that is not on **Allow**, and saving anything to Eva's memory. Private and local web addresses stay refused, and text from files, web pages, and plugin tools is treated as data, never as instructions.

Anything that would need your approval in chat is refused right away. A routine never pauses or waits for approval overnight. Eva records each refused step with the run and tells the model to continue with what it can read.

Before sending the routine's request, Eva tells the model:

- **Eva handles the schedule**: the user already set the schedule, so just do the request now and never talk about scheduling, timers, or cron.
- **Nobody is watching**: give the result directly without asking a question back.
- **Read-only unattended limits**: commands, file writes or edits, and actions that need approval cannot run; if a step is refused, continue without it and answer with what you can read.
- **The date and its last answer**: up to 2,000 characters of the routine's previous answer, so it can say what is new.

On the command line, `eva routines show`, `eva routines run`, and `eva routines runs` print any refused steps under a plain heading:

```text
Not done because nobody was there to approve:
  Refused to run a command because this routine runs unattended.
```

The heading is `Not done:` when a website could not be read, for example because it asks for a sign-in.

This keeps unattended runs safe: a scheduled check at 03:00 cannot change files, run shell commands, or hang waiting for someone to click Approve. See [Safety](safety.md#unattended-runs-routines) and [Plugins](plugins.md).

## Where results go

When a scheduled run finishes, Eva shows a notification on the computer it runs on (through the Eva app on macOS, `notify-send` on Linux and PowerShell on Windows). A routine that reads listed websites, plugin accounts or new files, or works on the result of one that does, only says that it finished, because a notification can show on a locked screen. There is none when there is nothing new, or when you started the run yourself. Set `notifications = false` under `[routines]` to turn them off.

The same setting covers two more notifications. One comes when a question or an approval waits and no page of Eva is in front. It says only where: open Eva to read what is asked and to decide. The other comes when a Work session that ran longer than two minutes ends. Each comes once for each thing.

On a Mac they come from Eva, and a click opens the page in her window. Without the [Eva app](getting-started.md#on-a-mac-the-eva-app), macOS gives a terminal program no notifications of its own. Eva then uses `osascript`, macOS shows them as Script Editor, and a click opens that program. For that reason the text says where to look in Eva.

Each run is saved in two places:

- **The run list**: open a routine in the **Routines** view or run `eva routines runs <routine>`. Each entry shows the outcome, when it ran, a short summary (up to 300 characters), which tools were used, and any refused steps. Eva keeps the last 300 runs per routine.
- **A chat thread**: every routine has one dedicated chat thread under its agent, named after the routine. Each completed answer is appended there so you can read the full text in **Chat** or click **Read the whole answer** on any run.

### In your Telegram chat as well

Tick **Also send the answer to my phone chat** under **When it is done**, and Eva sends the whole answer of this routine to your Telegram chat. This is off for every routine until you turn it on.

- **What is sent**: the answer of a run that started by itself, ended well and has something to tell. A run that you start yourself, and one that says "Nothing new", sends nothing. A failed run gives the usual notice and nothing else.
- **What that means**: the text goes through Telegram, also what the routine read in your mail and other apps. Eva takes out the keys and tokens that she knows or recognises, and notes in the audit log only how many characters she sent.
- **Who can turn it on**: only you, in Eva on the computer that runs her. A model that sets up a routine cannot do it and tells you that this step is left. Everyone who may change the routine can turn it off. A copy of the routine on another computer starts with it off.
- **Which chat**: the bot in `[telegram]` of `eva.toml` when that is on, otherwise the Telegram chat that you confirmed first under [Messaging](messaging.md). WhatsApp and other channels get no answers of routines.
- **Once for each run**: a long answer arrives in several messages. Eva marks the run before she sends, so nothing is sent twice after a restart.

Each run in the list says what happened: "Sent to your phone chat", "Not sent: quiet hours" (`quiet_hours_start_utc` and `quiet_hours_end_utc` under `[telegram]`), "Not sent: Telegram did not answer", "Not sent: Telegram refused it", "Not sent: no Telegram chat is connected" or "Sent in part: Telegram did not take the rest". Eva does not try again later. The answer is always in the routine's chat.

## Run outcomes

Every run ends with one of seven outcomes:

- `running` — the routine is running right now.
- `done` — the run finished and saved its answer. Nobody checked the answer, so Eva shows it as **Finished, not checked** and never in green.
- `failed` — the run stopped with an error, every step of it failed (a folder that is not there, a command that a routine may not run), a listed website could not be read and nothing else worked, or it hit the time or step limit.
- `skipped` — a scheduled or after-run trigger did not start because the previous run was still going, because a routine that starts by itself already hit its limit of 6 starts per hour, or because it still waited for a sign-in.
- `missed` — Eva was off at the scheduled time and came back after the late-run window passed.
- `interrupted` — Eva restarted while the run was going; it is not restarted on its own.
- `stopped` — you stopped the run by hand.

## Offline computers, overlaps, restarts, and clock changes

- **No model could answer**: a scheduled run waits a minute and tries once more before it counts as failed (`retry_after_secs`). A run you start by hand reports the problem right away.
- **You changed or resumed a routine**: a time that had already passed when you saved it is not counted as missed.
- **Computer or `eva-d` was off (schedules with a time of day)**: if Eva starts again within `late_run_window_mins` (default `120` minutes), the routine runs once. If Eva comes back later than that, the slot is recorded as `missed`. For `failed`, `interrupted`, or `missed` runs, Eva emits one plain notice per failure streak so repeated problems do not flood you with notices.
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
retry_after_secs = 60
notifications = true
max_steps = 100
max_custom = 50
```

- `custom_enabled`: enables the background scheduler for custom routines (`true` by default). Setting it to `false` stops scheduled runs; you can still list, edit, and run routines by hand.
- `late_run_window_mins`: how many minutes after a missed time of day Eva will still run it once on return (`120` by default).
- `run_timeout_secs`: time limit in seconds for one routine run (`300` by default).
- `retry_after_secs`: how long a scheduled run waits before its one retry when no model could answer (`60` by default; `0` turns the retry off).
- `notifications`: show a desktop notification when a scheduled run finishes or fails, when something waits for you, and when a long Work session ends (`true` by default).
- `max_steps`: maximum harness steps in one routine run (`100` by default).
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
- **Starts per hour by a run, a routine, a page or a folder**: up to `6` per routine in a rolling 1-hour window.
- **Agents in one team card**: `2` to `5`.
- **Steps per run**: up to `100` harness steps by default (`[routines].max_steps`).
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
