# Models and lanes

For **OMP** or **FreeHand** with an OpenRouter Free account, see [Use a named account](model-connections.md). You can try it with one file and no local model.

Eva separates local model selection (`eva recommend`, `eva models`, `eva serve`, `eva endpoints` — see [Local models](local-models.md)) from how the background service `eva-d` routes chat and background work across one or more model backends (`eva-router` and `eva-turns`).

## Native presets

Choose **Models → Native presets** or run [`eva native`](commands.md#eva-native).
The main model answers and handles any changes. The worker investigates separate
questions and reports back. Leave the worker blank to use the main model for both.
You can also assign a planner, reviewer, researcher or individual read tools.
Helpers can make additional model calls and see their assignments and the files
they read. **A worker is not a backup.** A preset pins the lineup. If the main
model cannot answer, Eva does not use another model or billing account instead.

Save a name and choose **Use as default** to apply it on this computer. Saving
alone leaves the current selection in place. Eva uses exact IDs for enabled,
compatible model lanes in `eva.toml`. Each needs a unique ID, a model name and
permission to answer (`purposes` omitted or including `reasoning`). Use `vertex`,
`openai` (including OpenRouter) or `codex` with Codex's own sign-in and no key.
A `cli` entry runs a whole program and cannot act as a Native worker. A missing
or skipped lane needs attention. `eva native list` shows the saved choices, not
a live test of the servers or subscriptions. Eva keeps names and IDs in
`native-presets.json` in the Eva data folder, not credentials or permissions.

![The daily-work preset shows the main model and its read-only worker before you choose Use as default](images/native-presets.png)

| Where | When the default applies |
| --- | --- |
| Native Chat and tool-enabled Work | Automatic choices use the preset. An explicit account, model, or agent plan takes priority. Chat checks a change of destination before sending history. |
| Terminal | A fresh connection without a saved folder choice uses the preset. Use `--preset NAME` for one run or `--no-workers` to work alone. |
| Bots | Ordinary Native bot turns follow Chat. A paired text-only channel uses only the main model. |
| Scheduled work | Custom Native routines without a pin use the preset. Unattended workers only read. Private steps cannot delegate. |

Work sessions remember the preset and the order of the model lanes. If these
change before a queued message runs or a session resumes, choose a specific
model or start a new session. Eva compares lane IDs. Changing the server behind
an existing ID keeps that ID, so use a new one when changing destinations.

In Native Chat, bots, custom routines and one-shot terminal runs, Eva offers
helpers when you select a Native preset or request a team with `swarm` or
`orchestrate`. For a routine, put the request in its saved instructions.
The agent’s permissions and the session mode still apply. Interactive folder
chats and tool-enabled Work keep their existing helper tools. The main model
can handle the entire request itself. A preset does not turn a
text-only session into a tool session or switch another program to Eva Native.
Classic and external runners keep their own configuration.

### Example: Vertex first, a local backup, or named specialists

These are two different choices. Start with two lanes in `<EVA_HOME>/eva.toml`.
Set `chat_engine` at the top level, replace the example project and local model
with your own, and restart Eva. This example uses a Google Cloud sign-in;
[other ways to sign in](#gemini-on-google-vertex-ai) are described below.

```toml
chat_engine = "harness"

[[lanes]]
id = "carbon"
kind = "vertex"
model = "gemini-4-carbon"
thinking_level = "high"
project_id = "example-project"
location = "global"

[[lanes]]
id = "desk"
kind = "openai"
base_url = "http://127.0.0.1:8080/v1"
model = "demo-model"
```

For automatic backup in the running Eva, use the order, **without** an active
preset. In Models, allow the next model to take over. Check the whole list:
omitted lanes follow the ones you name. Use `eva lanes skip NAME` for each one
you do not want, or set `enabled = false` in the file and restart Eva.

```sh
eva native clear
eva lanes order carbon desk
eva lanes use carbon
eva lanes order
```

For named specialists instead, try a preset once before making it the default:

```sh
eva native add coding --primary carbon --worker desk --role planner=carbon --role reviewer=desk --role researcher=desk --tool read_file=desk
eva run --preset coding "Review the parser"
eva native use coding
eva native list
```

`eva native clear` returns unpinned Native jobs to automatic selection. For a
single local run use `eva run --lane desk "Review the parser"`. Standalone
terminal runs do not inherit the running service's backup list. To give one
agent a primary and **only** the backups you choose, use its own model and
backup choices in Agents instead of pinning a preset.

For an optional OpenRouter lane, use `eva lanes add router --service openrouter
--model MODEL --key-from-vault` with the provider's full model ID. Adding a lane
also puts it in the file order. Do not leave it enabled as an automatic backup
if you only want it on request. For the [Codex lane](#a-chatgpt-plan-as-a-lane),
set `model` explicitly before using it in a preset. Claude and Grok plans stay
in Claude Code and Grok Build (`/login claude`, `/login grok`); they are not
Native API keys or preset lanes.

## Switching models during a folder chat

When you use `/model` or `/login` to change provider or account, your next message can share earlier messages with the new destination. Eva warns you in the terminal when it detects this change. A message waiting for that choice goes back to the input line so you can decide. Use `/new` to start fresh. Some saved chats lack the details Eva needs to recognise the previous destination.

## OpenRouter Nitro

OpenRouter gives faster providers priority on Nitro routes and may charge more. In Chat, Work or **Models → Presets and all models**, search for `:nitro` or paste a full ID such as `demo/chat:nitro`. In the terminal, use `/model`.

In the web app, choose the OpenRouter account you want to use. Eva can offer a Nitro route for a chat model on that account’s list even when the provider lists only the base model. This needs a direct OpenRouter account that can use paid models. Searching saves nothing. When you select a route, Eva keeps its full ID and the account you chose.

## Gemini on Google Vertex AI

Google Cloud bills Vertex AI usage separately from a Gemini or ChatGPT subscription. If you already use [Vertex through OMP](more-coding-agents.md#use-omp-with-chatgpt-or-vertex), you can keep using OMP without adding an Eva Native model.

### With an API key

One key is enough for Gemini 4 Neon, Carbon and Hydrogen. After you add it for one of them, all three stand in `/model`, in the model menu of Chat and Work and on the Models page, each with its own thinking levels. Eva takes none of the other two by herself. When your key may not use one of them, Google's refusal is told in one sentence, and the others go on working.

For Vertex AI you can use an API key, a Google Cloud service account file or your Google sign-in.

- In the terminal, open `/login` and choose **Google Cloud (Gemini)**. On the Models page choose **Add an account** and **Google Vertex AI**. Pick **API key** for a file with the key on one line, or **Service account file** for the JSON file from Google Cloud. Type or paste its path. Keep the file private and in place. Eva saves the path in `eva.toml` and reads the file again when needed. It warns if it finds that other users can read the file.
- The command line also accepts `eva lanes add gemini --service vertex --key-file PATH`. Use `--credentials-file PATH` for a service account file. The options `--key-from-vault` and `--key-env VAR` still work. Without `--model` the starting model is `gemini-4-neon`.
- In `<EVA_HOME>/eva.toml` use a `[[lanes]]` entry with `kind = "vertex"`, `model`, and one of `api_key_file`, `credentials_file`, `api_key_env` or `api_key_vault`. For a service account Eva sets `GOOGLE_APPLICATION_CREDENTIALS` only for the copy of `gcloud` it starts. Without the Google Cloud CLI, use an API key.
- When choosing between Google connections, Eva tries a key or service account before a personal Google sign-in. Keys can expire or be revoked. After Eva sees that your personal sign-in has expired, the terminal can offer a service account on the next start. You can also use `eva doctor`. The offer requires a usable file in `GOOGLE_APPLICATION_CREDENTIALS` and no other working Google key or service account. Eva asks before saving it. File paths in those settings count as secrets when Eva checks a proposed action.
- A saved chat remembers whether it used a key or a service account. If that kind of sign-in is gone, Eva stops and asks you to choose a model. An expired personal sign-in can use a key for the same model. Eva tells you when that happens.

#### On Windows, from an empty Eva

In PowerShell, with Eva installed and nothing set up yet:

```powershell
eva lanes add gemini --service vertex --key-from-vault
eva
```

The first line asks for the key without showing it, asks Google with it once, and keeps it in the Windows Credential Manager. In the second one, type `/model` and choose Neon, Carbon or Hydrogen, and `/effort` for how long it thinks. New chats in that folder keep the choice. Nothing has to be restarted for `eva` and `eva run`.

For Chat and Work in the web app, paste the key in **Models → Add an account → Google Vertex AI**: it counts at once, and `eva` and `eva run` on this computer use it too, so you need no `eva lanes add` then. The other way round, Eva in the background takes a key from `eva lanes add` after `eva service restart`. When `eva.toml` has a Vertex key of its own, a chat in a folder shows that one.

With a service account instead of a key, install the Google Cloud CLI, and name the file and its project for your Windows user:

```powershell
[Environment]::SetEnvironmentVariable("GOOGLE_APPLICATION_CREDENTIALS", "C:\Users\you\keys\eva.json", "User")
[Environment]::SetEnvironmentVariable("GOOGLE_CLOUD_PROJECT", "example-project", "User")
```

Open a new PowerShell window. The three models then stand in `/model`, without `eva lanes add`. Eva never opens that file: the Google Cloud CLI does, and Eva gets a short-lived token from it. Eva in the background sees both names when she starts from a session that has them, so sign out of Windows and in again.

#### Where the key stands

The key may stand in the system's credential vault, in `<EVA_HOME>/secrets.env`, or in the environment. Prefer one of the first two. At the start, Eva takes the key variables of all Vertex entries in `eva.toml` out of her own environment, so the agents, commands, terminals, editors and Git filters she starts do not inherit them. On Linux, though, a command can still read the environment Eva was started with. Eva hides the key in the output of such a command, but not a copy the command changed first. After you add an entry with a new variable, restart Eva.

Eva sends the key only to Google in the `x-goog-api-key` header (or to an address on this computer that you set in `EVA_VERTEX_BASE_URL`), and never falls back to the Google Cloud sign-in when the key is refused or missing. When you add the model in Models or with `eva lanes add`, Eva checks the key with one short question, and `eva lanes list --check` asks it again.

To change a key, paste the new one in Models, or change the variable. For a key that `eva lanes add` put into the vault, remove the model with `eva lanes remove NAME` and add it again.

The first Vertex entry in `eva.toml` says which sign-in `eva` and `eva run` use. A `project` or `location` in the `[vertex]` section of `settings.toml` belongs to the Google Cloud sign-in and does not go along with a key. When the model of a conversation with a key is switched off or removed, `eva run --continue` stops and says so, instead of going on with the other sign-in.

An agent such as OMP that signs in to Vertex AI by itself does not use this key: set it up in that agent, and if you use a variable for it, give it another name than the one Eva reads.

### With the Google Cloud sign-in

Open **Models → Add an account → Google Vertex AI** for setup instructions. For **Eva Native**, use a [Google Cloud project with billing and the Vertex AI API enabled](https://docs.cloud.google.com/gemini/platform/models/start/gcp-auth). The operating system user running Eva needs the Google Cloud CLI on its path and working Application Default Credentials (ADC). A regular `gcloud auth login` is separate. If ADC already works, keep it. Otherwise, [`gcloud auth application-default login`](https://docs.cloud.google.com/sdk/gcloud/reference/auth/application-default/login) on the Eva host replaces the previous local ADC sign-in for that user and can affect other apps. A service account works through `GOOGLE_APPLICATION_CREDENTIALS`. Name its project in `GOOGLE_CLOUD_PROJECT`, or for `eva` and `eva run` with `eva settings set vertex.project PROJECT`; Gemini 4 Neon, Carbon and Hydrogen can then be chosen without a `[[lanes]]` entry, and `eva run --model gemini-4-carbon "TASK"` uses it when nothing else is set up. Without a name `eva run` takes none of them by itself and lists the three. Eva waits up to 45 seconds for `gcloud` to hand out a token and tries once more if it times out, while a missing or expired sign-in is reported at once.

Without `gcloud`, for example in a container, `eva` and `eva run` can reach Gemini through a relay of your own: a server that holds the Google sign-in and passes the requests on. Give its address with `--server` or `EVA_VERTEX_BASE_URL` and its key in `EVA_VERTEX_RELAY_KEY`. With this key, plain `http://` is allowed on this computer and in your own network; with a Google sign-in it is allowed only on this computer. Every other address needs `https://`.

If Models already lists your Vertex model, skip the file edit. Otherwise, add this example to `<EVA_HOME>/eva.toml`, replace the project ID and check [model availability by location](https://docs.cloud.google.com/gemini/platform/resources/locations). Restart Eva. The first `[[lanes]]` entry replaces the older `[models]` list, so include any existing models you want to keep.

```toml
[[lanes]]
id = "vertex"
label = "Google Vertex AI"
kind = "vertex"
enabled = true
project_id = "example-project"
location = "global"
model = "gemini-4-neon"
```

**Signed in** means Google Cloud accepted the sign-in on this computer. It does not confirm access to that model, permission to charge the project or remaining quota. If the check fails, verify the host user, Google Cloud CLI and project before changing an existing sign-in.

When a Google Cloud sign-in is missing or has run out before any output arrives, Chat, Work, `eva` and `eva run` can use the same Gemini model through an enabled Vertex API key lane or saved key model and say so once per session. This can change the bill even when you named the lane. An explicit project, a Native preset or switching off takeover prevents this automatic key retry. An agent's own backup list does not gain an extra account. Transient errors such as HTTP 429, 5xx or timeouts never trigger this sign-in retry. When no API key is available, a Work session stays in **Needs you** with the command to sign in again.

### Changing over from `[models.tier1_vertex_adc]`

The older `[models.tier1_vertex_adc]` section takes no API key. To sign in with a key, add a `[[lanes]]` entry instead; because the first `[[lanes]]` entry replaces the whole `[models]` list, add your other models there too.

To start new chats with Vertex, choose it under **Default model** in Models. Work sessions, chats and projects that have a model of their own keep it. If Vertex does not answer, the next model in the list below it takes over, unless you switch that off. A Work session that starts with a chosen model stays with it.

## A ChatGPT plan as a lane

Eva Native can use the models of a ChatGPT plan [through the Codex program](agent-sign-ins.md#a-chatgpt-plan-in-eva-native). You can choose them in Chat and Work without a lane. To give the plan a place in the model order, for example behind your own server, add an entry:

```toml
[[lanes]]
id = "chatgpt"
label = "ChatGPT plan"
kind = "codex"
model = "gpt-6-luna"   # leave it out for the model Codex uses by itself
thinking_level = "low" # leave it out for High when supported
```

Add it in `eva.toml`; `eva lanes add` is only for services with an address. The entry uses the sign-in that Codex itself has. `bin` names the program when `codex` is not on Eva’s path. When the plan has reached its limit, the next model in the order answers.

## How Eva uses your Claude and ChatGPT

| What you have | How Eva uses it | In Eva Native |
| --- | --- | --- |
| Claude plan | Through Claude Code, unchanged and with its own sign-in. Eva never reads, copies or sends that sign-in. | No. Choose **Claude Code** in Chat or Work |
| Anthropic API key | Directly, through Anthropic’s own interface (Messages) | Yes |
| ChatGPT plan | Through the Codex program and its sign-in, or with [Eva's own sign-in](agent-sign-ins.md#sign-in-with-chatgpt-in-eva-herself) | Yes |
| OpenAI API key | Directly, through OpenAI’s own interface (Responses) | Yes |
| OpenRouter key | Claude and GPT models like every other model of OpenRouter, through chat completions | Yes |
| Claude on Vertex AI or Amazon Bedrock | Not yet | No |

A plan does not pay for an API key, and a key does not use up a plan. With a key of Anthropic or OpenAI, Eva Native:

- offers the effort levels that the service names for the model, or that Eva knows for this kind of model;
- sends the model its own thinking again with the next step, so it does not have to start over. Eva cannot read that part, and no other service gets it;
- marks for Anthropic what it may keep in its cache. OpenAI does that by itself. Both charge less for a request that they have read before;
- sends pictures and PDFs as they are. A model that refuses a PDF gets its text. When the pictures of a conversation are larger than 24 MB together, only the newest go along, and Eva names the others. A picture that Claude does not take, because it is above 7.5 MB or has a side of more than 3,000 pixels, goes as a smaller copy when `sips` (part of macOS), `magick` or `ffmpeg` is there. Without one of them Eva says which picture the model does not get. GPT gets the first picture of a GIF that moves;
- asks again when the service is overloaded, and says in plain words when the key is wrong or the credit or a spend limit has run out.

Enter the key once: with `/login anthropic` or `/login openai`, in **Models**, or with `eva lanes add claude --service anthropic --model <MODEL> --key-from-vault` (`--service openai` for OpenAI). For DeepSeek, **DeepSeek API** (`/login deepseek`) uses a DeepSeek key and the [official model names](https://api-docs.deepseek.com/) `deepseek-flash` and `deepseek-v4-pro`, while **OpenRouter** uses your OpenRouter model ID and billing; the [DeepSeek Harness account](https://github.com/deepseek-ai/deepseek-harness/blob/master/packages/account/deepseek-account/README.md) stays with that client.

### Which sign-in works where

| Sign-in | In Eva Native | Otherwise |
| --- | --- | --- |
| ChatGPT plan, through Codex or Eva's own sign-in | Yes | Choose **Codex** in Chat or Work |
| Google Cloud (Vertex AI) | Yes, through `gcloud` or a Vertex AI key | Choose **OMP** or **FreeHand** |
| API accounts such as OpenRouter, OpenAI, Anthropic, Google Gemini, DeepSeek or xAI | Yes, with the key you saved in Eva | OMP and Pi can use the same account |
| Claude plan | No. The plan is for Claude’s own programs | Choose **Claude Code** and one of its models |
| Google AI plan in Antigravity | No. The plan is for Antigravity | Choose **Antigravity** and one of its models |
| Grok plan in Grok Build | No. The plan is for Grok's own program | Choose **Grok Build** (or an xAI key for Eva Native) |
| GitHub Copilot, Cursor, Kimi Code, Qwen Code, OpenCode, Goose, Gemini CLI | No | Choose that coding agent in Chat or Work |
| Sign-ins in OMP or Pi | No | Choose **OMP**, or **Pi** for Chat |
| ChatGPT in FreeHand | No | Choose **FreeHand** |

For OMP and Pi, Eva starts the program itself, with its own models. Eva Native does not borrow their sign-ins. OMP adds instructions of its own to every conversation and has no way to take over a conversation that has already begun. Pi takes tools only from an extension written for it.

### Choose a model and a default for a signed-in agent

In **Models**, open **Manage** beside a checked Codex account and choose **Choose model**. Eva asks the installed Codex app-server for the models it offers. Select one and save, or select **Codex default** to return control to Codex. Eva leaves your standalone Codex settings alone.

In Chat, the model button beside **Send** also sets a model and an effort for Codex, Claude Code and Antigravity. That choice applies to your next messages and replaces the saved model for them. See [Effort levels](#effort-levels).

**Agent default** shows **Sign-in not checked** until you pick the agent, open its model list, choose **Recheck** or send it a message. Eva then runs the agent’s own status command: `codex login status`, `claude auth status` or `agy login --status`. If the agent is signed out, Eva keeps your message in the composer and shows **Sign in**. Choose **Send anyway** if you know the check is wrong.

**Manage → Make default for chats** starts new chats with this sign-in. It is the same choice as **Default model** at the top of Models, where you also choose the model for new Work sessions. Changing the default does not move earlier messages or retry a request through a different subscription.

## Chat engine and chat modes

`eva-d` supports **Eva Native**, **Microsoft FreeHand**, connected CLI agents, and `classic` mode, controlled by `chat_engine` in `<EVA_HOME>/eva.toml` or switched live on the **Models** page (`PUT /api/settings/harness`, persisted immediately without a restart):

- **`harness` (Eva Native)** (written by `eva setup` on new installs): runs chat turns through `eva-turns` and `eva-harness`. Agents can read files, read web pages, use starter-kit skills, ask structured clarifying questions (`ask_user`), track checklists (`update_todo`), deliver rendered images inline (`send_file`), use saved MCP plugins (with automatic loading in `use_plugin_tool`), and ask before running commands or unapproved plugin tools.
- **`freehand`**: drives **Microsoft FreeHand** (`freehand acp` over stdio primary, `-p - --json` NDJSON fallback) with Eva's embedded skills, slash commands, `pre_bash` safety hook, and MCP server.
- **`omp`, `claude`, `codex`, `agy`**: drives the installed vendor CLI (`omp`, `claude`, `codex`, or `agy`) directly using safe flags only (plan mode passes read-only/plan flags; permission-skip flags are never passed), streaming progress and normalizing structured question prompts into Web Chat cards.
- **`classic`** (default when `chat_engine` is omitted from an older `eva.toml`): sends chat messages straight through `eva-router` to the first answering `[[lanes]]` entry and saves the reply, without harness tools, approval cards, or starter-kit skills.

Every interactive chat engine supports four **chat modes** (`chat_mode`). For the command-line agents they are the choices of the mode button in Chat. Eva Native uses `chat` without a project, `build` in a project and `plan` with **Plan first**:

- **`chat`**: conversational Q&A and quick help.
- **`freeform`**: lightweight all-batteries-included autonomous execution that explores, uses connected tools and plugins decisively, tracks progress with `update_todo`, asks via `ask_user` only for meaningful forks, delivers generated images inline, and drives to a verified conclusion.
- **`plan`**: read-only planning and clarifying questions before changing anything.
- **`build`**: full editing, tools, and Workbench handoff.

Switch the global `chat_engine` from the command line with `eva settings`:

```sh
eva settings show
eva settings set chat_engine harness
eva settings set chat_engine classic
```

To give one assistant a different starting agent, set `chat_engine` under its section in `<EVA_HOME>/eva.toml` and restart Eva. For example, this starts new Scout conversations with OMP.

```toml
[agents.scout]
chat_engine = "omp"
```

In Chat, select **Scout** from the assistant list. Check the agent and account beside your message. A preferred OMP sign-in or an API account chosen for OMP can apply here. A preferred sign-in for another agent cannot replace Scout’s choice. An unavailable agent stays visible so you can change it. If Eva cannot check your default account, use **Refresh** to retry with your draft intact. Existing conversations and explicit draft choices keep their destinations.

**Models → Agents & Defaults → This computer** changes the Eva host you have open. To change a paired computer’s defaults, open Models in Eva on that computer. Older choices recorded here for a paired computer remain local. Pairing never transfers sign-ins or API accounts.

## Connected agents and FreeHand

In the menu of models of the message box and under **Settings → Models & Agents → Chat defaults → Agent availability**, Eva lists every chat-capable agent installed on the server (`Eva Native`, `FreeHand`, `Oh-My-Pi (OMP)`, `Claude Code`, `Codex CLI`, and `Antigravity`) with a live readiness dot and a one-click **Web Terminal** sign-in link whenever a CLI agent needs authentication.

### Microsoft FreeHand

In **Models → Agents & Defaults → FreeHand tools** on this computer, choose **Install or update**. The six skills, five slash commands, `pre_bash` hook and Eva MCP server entry are specific to FreeHand. Existing project trust stays in place. You can also use the command line.

```sh
eva freehand setup
eva freehand status
```

Supported FreeHand providers (configured under `[freehand]` in `eva.toml` or in **Settings**):

- **`default`**: uses whatever connection is active in `~/.freehand/config.json`.
- **`vertex`**: **Google Vertex AI (gcloud ADC)**, set up natively via `freehand login vertex --default` (or the `freehand-login-vertex` preset in the Web Terminal). Eva checks readiness from non-secret `~/.freehand/config.json` and whether the `gcloud` ADC file exists — never reading credential file contents or `~/.freehand/auth.json`.
- **`openai-responses`**: ChatGPT / OpenAI sign-in (`freehand login --no-browser` or `freehand login openai`). Eva sends no model to the ChatGPT plan unless you choose one, so FreeHand uses its own ChatGPT default.
- **`anthropic`**: Anthropic API key (`freehand login anthropic`).
- **`copilot`**: GitHub Copilot (`freehand login copilot`).
- **`openai-chat`**: isolated local OpenAI-compatible model server (for example `llama-server` or an Eva local lane). Runs under `<EVA_HOME>/freehand-local` with `auth = "none"`, thinking extras enabled by default (`enable_thinking = true`), and zero interference with `~/.freehand/auth.json`.

Example `[freehand]` block in `<EVA_HOME>/eva.toml`:

```toml
[freehand]
enabled = true
provider = "vertex"        # default | vertex | openai-responses | anthropic | copilot | openai-chat
effort = "medium"          # low | medium | high | xhigh | max
enable_thinking = true
switch_on_limit = true     # move to your ChatGPT plan when Gemini reaches its limit
```

#### Switching connections

`eva freehand switch chatgpt` (also `openai` or `openai-responses`) moves FreeHand to your ChatGPT plan. It reuses FreeHand's own ChatGPT connection (in a fresh FreeHand setup that is the connection called "OpenAI") instead of adding a second one, and writes no model unless you pass `--model`, so FreeHand uses its own ChatGPT default. Settings left from Google Vertex AI (model, address, sign-in mode) are cleared from the active settings and kept with the Vertex connection, so `eva freehand switch vertex` brings Vertex back exactly as it was. The same switch is in **Settings → FreeHand connections**.

#### When Gemini reaches its limit

With `switch_on_limit = true` (the default), if a FreeHand chat turn fails because the active connection reached a quota or rate limit (for example HTTP 429 or `RESOURCE_EXHAUSTED` from Vertex AI), Eva switches FreeHand to your ChatGPT plan and tries the turn once more. The reply then says: "Gemini reached its limit, so FreeHand switched to your ChatGPT plan. Switch back in Settings or with `eva freehand switch vertex`."

- It only happens when FreeHand has a ChatGPT sign-in (Eva checks that the sign-in file exists and never reads it) and the turn did not already use ChatGPT.
- FreeHand stays on ChatGPT afterwards. Eva never switches back by itself, and a limit on ChatGPT never moves FreeHand to Vertex.
- If ChatGPT has reached its limit too, Eva shows the original error.
- Eva tries the turn again only when the first try ran no steps (no command, file edit or other tool). If a step had already run, FreeHand still moves to your ChatGPT plan, but Eva does not repeat the turn. The reply then says: "Gemini reached its limit, so FreeHand switched to your ChatGPT plan. Some steps had already run, so Eva did not repeat them. Send your message again to continue."
- A retried turn starts a fresh FreeHand session.

Turn it off with `switch_on_limit = false`, or with `PUT /api/settings/harness` and `{"freehand": {"switch_on_limit": false}}`. `eva freehand status` and `GET /api/settings/harness` (`freehand.active_connection`, `freehand.active_connection_name`, `freehand.active_is_chatgpt`, `freehand.switch_on_limit`) show which connection is active and whether the switch is on.

## How lanes work

In `eva-d`, model backends are configured as an ordered list of `[[lanes]]` in `<EVA_HOME>/eva.toml`.

Every request carries a `ModelPurpose`:

- `reasoning` — main chat replies, planning, and synthesis.
- `fast_tool` — quick triage, tool loops, drafts, and watchers.
- `compaction` — memory compression and gate checks.

For each request, `eva-router` walks the `[[lanes]]` list from top to bottom:

1. It skips any lane with `enabled = false`.
2. It skips any lane whose `purposes` list is non-empty and does not include the request's purpose. An empty `purposes` list means the lane accepts all purposes.
3. It calls the first matching lane. If that lane fails, times out, or is unreachable, `eva-router` moves to the next matching lane in order.
4. If no lane answers, Eva returns a plain offline message rather than hanging or hiding the failure.

When `[[lanes]]` is present and non-empty in `eva.toml`, it replaces the legacy `[models]` sections.

## What answers, and what takes over

One place decides this: **Default model** on the Models page. The model you choose for **Chats** answers new chats. If it does not answer, the next one in the list below it takes over, and a line under the answer says so. You need no file and no restart.

- **Make default** puts another model in front. The one that was the default before stays behind it as the first that takes over, unless its account needs a repair. The switch for taking over stays as you left it.
- Drag a row, use its arrows, or press Alt and an arrow key to change who comes next.
- The switch of a row says what it does. A model of the settings file is **Used everywhere** or **Not used anywhere**: routines and notes use it too. Its account stays on the page, with **Use it again**. A model that you added yourself **Takes over** or **Does not take over**.
- **Add a model** lets a model of a saved account take over too, such as one of OpenRouter or a ChatGPT plan. It takes over in Chat only. Routines and notes keep to the models of the settings file. Eva sends a chat to such an account only when you added it here.
- The switch above the list ends all of this: then only the default answers, and nothing answers while it is not ready.
- **Other programs**, at the end of the list of models, starts new chats in FreeHand or another installed program that chooses its own model.

An open chat uses the model in its message box. A choice there counts for that chat. In the side menu of a model, **Make default for new chats** changes the default from the message box.

Whether a model can take over depends on the default:

| The default for chats is | When it does not answer |
| --- | --- |
| A hosted model in the settings file, such as Google Vertex | The next one takes over. You can switch that off. |
| A model on this computer or home network | An all-local order can take over. When the list also includes a hosted model, subscription or program, only the first model answers until you allow takeover. Eva remembers this switch when you change defaults. |
| A Native preset | Only the main model answers. Worker and specialist choices apply to delegated work. |
| A model of an account, such as an API key or a ChatGPT plan in Eva Native | The first time, one line asks whether the next one may take over, because the chat then goes to another provider. Until you answer, only this model answers. Eva remembers your choice when you choose another default. |
| A program with a sign-in of its own, such as Codex, Claude Code or OMP | It answers by itself. No other model can take over. |

A model that you picked for one chat, or for an agent, is never replaced by a model of another account. One exception: a chat with exactly the model and account that is also the default follows the same list.

**Work sessions** have a default of their own. A session stays with its model and no other one takes over. While you have not chosen a model for Work and it runs in Eva Native, it follows the default for chats and its list. The page says which of the two holds.

There are more ways to change the same choice:

- **Ask Eva** in Chat: "make Gemini my default", "use the local model when Google does not answer" or "never use the local model". She shows one card and changes nothing before you agree. The name of an account, such as "OpenRouter", means the model the account was set up with.
- **iPhone app**: the "Models, in order" screen. A model you put first there is the default for chats, too.
- **Command line**: on the computer Eva runs on, `eva lanes order`, `eva lanes use <name>`, `eva lanes skip <name>`, `eva lanes unskip <name>` and `eva lanes order --reset` (see [Commands](commands.md#eva-lanes)). `wb order` does the same.

What to expect:

- The change counts from the next chat message or routine run. A reply that is already being written finishes with the model it started with.
- Eva keeps your choice when she restarts. It sits on top of the file: models you did not place keep the file's order after the ones you placed.
- A model that is switched off in the file (`enabled = false`) stays off whatever you choose. Switch it on with `eva lanes on <name>` and restart Eva.
- Eva refuses a change that would leave no model switched on.
- If you later remove a model from the file, Eva ignores it in your saved order.
- `eva lanes move`, `eva lanes on` and `eva lanes off` still change the file itself, and only take effect after a restart.

Not covered: when Eva looks something up live with the omp helper (`omp_subagent.rs`), that helper tries its own fixed list of omp presets in a fixed order. Changing the order here does not change that list.

## When a model does not answer

When the next model may take over, it does so for every failure of the first one, also when an account cannot be used at all: its key was refused, its plan is used up or its server is away. The line under the answer says what was wrong, for example "Demo Coder did not answer, so Demo Writer took over. The model server rejected access." When you can repair the account, the same line has the button for it, such as **Change the key**.

When no model may take over, the question stays without an answer. If new chats start with another model by now, the open chat offers **Answer with** that model. One press sends the question there, and the chat goes on with it.

The Models page keeps what Eva heard last from an account. After a refused key or a server that did not answer, the row says so with the time, until the account answers again or you change its key.

Eva tries a model again with every message, so a server that comes back is used without a restart. A key that you add to `<EVA_HOME>/secrets.env` while she runs is picked up within a minute. A key that you add to the credential vault is picked up when you press **Check again** under **Settings → Maintenance → Health checks**. When the vault is locked at the start, Eva waits two seconds for its password and then starts without the keys in it. She uses them as soon as you have answered the password window.

When no model can answer a chat message, the message says which models Eva asked and why each one failed. It then names one next step, for the model she asked first: for example starting its server, adding the missing key, installing its program or signing in to Google. The chat, the activity and the answer of the API say the same. The activity shortens long messages. The health checks give the same step for each model.

## Read-only backup lanes and moving to the next lane

A lane can be marked `read_only = true` in `eva.toml` so it acts as a safe fallback when your primary lane is unreachable or offline.

In `crates/eva-turns` (used by `eva-d` when `chat_engine = "harness"` is set in `eva.toml`; see [Architecture](architecture.md)):

- **Read-only tool enforcement**: When `read_only = true` on the answering lane, `effective_role` narrows the agent's `ToolRole` to `ToolRole::ReadOnly` regardless of what role the turn requested. Only read-only tools (reading files, listing folders, searching, reading skills) are offered to the model — it cannot write or edit files, run commands, or send anything.
- **Note under the answer**: When a read-only lane answers a turn, Eva attaches a `backup_model` notice under the answer in plain words:

  > This answer came from `<label>`. It can look things up but cannot start work or send anything, so those steps wait for you.

  If the lane's `label` is blank or `"Backup model on this computer"`, `<label>` is shown as `"the backup model on this computer"`.
- **A busy or unreachable server.** If another model is ready when you send a new request, Eva can move on to it immediately. With no alternative, Eva can follow a server’s request to wait up to one minute at the start. Once the model has taken a step, Eva keeps that work with the same model. She can retry for up to 15 minutes if the server is unreachable, the connection breaks or the server returns HTTP 429, 502, 503, 520 through 524 or 529. The limit includes the time spent on earlier retries of that step. Eva shows how long until the next try. Press Esc to stop waiting.
- **Other errors.** Eva can retry an interrupted reply before using any of its tool calls. Other temporary failures, such as HTTP 500 or 504, get at most three retries. A used-up quota or a refusal of access ends the wait.
- **Moving to the next lane**: As Eva tries lanes in order, it emits structured lane events (`lane_started`, `lane_failed`, and `lane_changed`) so the user can see which lane is answering and why Eva moved to the next one. Failover only happens if a lane fails **before** it writes text or calls a tool; thoughts alone do not count. Once a lane has started its answer, Eva does not silently retry the turn on a different lane.

## A network with a proxy

`eva run`, `eva chat --local` and Eva Native reach model servers with an `https` address through the proxy in `HTTPS_PROXY` or `ALL_PROXY` (an `http://` proxy; small letters work too). Servers on this computer, and names and ranges such as `10.0.0.0/8` in `NO_PROXY`, are reached without it, and so are addresses that begin with `http://`. Eva reads these variables when she starts.

## Supported lane kinds

Each `[[lanes]]` entry sets `kind` to one of three values:

| `kind` | Protocol | Key fields |
|---|---|---|
| `"openai"` | OpenAI-compatible HTTP chat completions server (such as `llama.cpp` or Ollama). At the addresses of Anthropic and OpenAI, Eva Native uses the [service’s own interface](#how-eva-uses-your-claude-and-chatgpt) | `base_url`, `model`, optional `api_key` |
| `"vertex"` | Google Vertex AI Gemini using an API key or the machine's `gcloud` ADC sign-in | `model`, `fast_model`, `location`, and `api_key_env` or `api_key_vault` for a key, or `project_id` for the `gcloud` sign-in |
| `"cli"` | Command-line model tool run as a subprocess with prompt on stdin | `bin`, `args`, `preset`, `probe_bin` |

Common fields supported on every lane:

- `id`: stable identifier reported in logs and health status.
- `label`: plain name shown in progress messages and backup-model notes.
- `enabled`: `true` by default; set to `false` to keep a lane configured without using it.
- `purposes`: list of `"reasoning"`, `"fast_tool"`, `"compaction"`, or omitted/`[]` for all.
- `read_only`: whether this lane is restricted to read-only work (`false` by default).
- `timeout_secs` controls how long Eva Native waits for the next part of a reply from a model server or Vertex AI. The default is 600 seconds. Eva can keep listening while the model sends pieces of its reply. A nearby server gets extra time to read a long request before its first word, one second per 128 bytes beyond 8 KiB, up to 43 minutes. On services that can think without sending progress, Eva allows at least ten minutes for the first word. After a full silent wait the model gets one more try unless another lane can take over. If the server stays silent, two waits at the default can take 20 minutes plus reading time. Limits you already set in `eva.toml` stay in place. Command-line tools have a separate limit for the whole call.
- `max_output_tokens`: optional cap on answer length for this lane. Without it, Eva Native lets a model use what it has: up to `65,536` tokens for the Gemini models Eva knows on Vertex AI, and up to half of the window, at most `32,000` tokens, for an OpenAI-compatible server whose window is known. A model of Anthropic or OpenAI at **Extra high** or **Max** may use up to `64,000`, because thinking counts too. When a server says that a model can write less, Eva asks again for less.
- `thinking_headroom_tokens`: extra output token room added for model thinking, where Eva does not already ask for more. `"vertex"` lanes use `6144` by default. `"openai"` lanes use `0` by default; set it for a local model that thinks before it answers, because local servers count thinking against the output limit.
- `thinking_level`: effort for `"vertex"` and `"codex"` lanes (`"low"`, `"medium"`, `"high"`, `"xhigh"`, `"max"`, or `"default"` for the model’s own level). A `"vertex"` lane that leaves it out uses `"high"` when supported. An `"openai"` lane sends it as `reasoning_effort`, or in the way of [Anthropic or OpenAI](#how-eva-uses-your-claude-and-chatgpt) at their addresses. For a model on your own server, `""` lets Eva choose and `"default"` keeps the model’s own level. See [Your own model server](#your-own-model-server).

## Effort levels

New model choices start at **High** when available. Eva tries **Medium**, then **Low**, when High is unavailable. Saved levels and explicit choices take priority. You can choose **Extra high** or **Max** on models that offer them.

Effort sets how long a model thinks before it answers. The model button of the message box opens a slider with the levels of the model. In the [menu of models](model-connections.md#choose-a-model), open the arrow at the end of a row to choose a level for another model. The one marked **default** is what the model gets when you choose none. The menu lists only the levels Eva knows the model takes. Some models have none, and the menu says so. If Eva still sends a saved level to such a model, the button shows it. Eva remembers the level you chose last for each model.

Eva takes the levels from the first of these that knows them: the list of models that the service itself gives (OpenRouter and Codex say it for each model), Eva’s own notes about the service, and Eva’s notes about the kind of model, such as GPT-6 or DeepSeek V4. See [What a service says about its models](#what-a-service-says-about-its-models).

With an account from **Models**, Eva Native can use another level for the messages you send next. The account keeps its own level, which OMP, Pi and Work use.

| Engine | Levels offered | How Eva sends the level | A level the model doesn’t take |
|---|---|---|---|
| Vertex AI: `gemini-4-neon`, `gemini-4-hydrogen`, Gemini Helium | Low, Medium, High, Extra high | `thinkingLevel` in the request | **Max** becomes **Extra high**, and the reply says so |
| Vertex AI: Gemini 3 Pro | Low, High | `thinkingLevel` | The nearest weaker level |
| Vertex AI: other Gemini 3 and newer models | Low, Medium, High | `thinkingLevel` | The nearest weaker level |
| Vertex AI: Gemini 2.5 and older | None | Not sent | Not sent |
| Eva Native with a ChatGPT plan | The levels Codex reports for the model, up to Max | With each request to Codex | The nearest weaker level, and Eva says so |
| OpenRouter API | The levels OpenRouter lists for the model. All five when it lists none | `reasoning_effort` | The nearest weaker level |
| DeepSeek API | Low, High, Max | `reasoning_effort` | The nearest weaker level |
| xAI API | Low, Medium, High, Extra high | `reasoning_effort` | The nearest weaker level |
| OpenAI API accounts | What Eva knows about the kind of model, for example Low to Max for GPT-6 | `reasoning.effort` from Eva Native, `reasoning_effort` from other agents | The nearest weaker level |
| Gemini API accounts | What Eva knows about the kind of model | `reasoning_effort` | The nearest weaker level |
| Groq, Mistral, Together and other services | What their list says, or what Eva knows about the kind of model. Often none | `reasoning_effort` | The nearest weaker level |
| Anthropic API accounts | The levels Anthropic lists for the model | `output_config.effort`, from Eva Native only | The nearest weaker level |
| Your own model server | The levels the server says it takes, and **Model’s own** | `reasoning_effort` | The nearest weaker level, and Eva says so |
| Codex | The levels Codex reports for the model | `-c model_reasoning_effort=…` | Codex decides |
| Claude Code | Low, Medium, High, Extra high, Max | `--effort` | Claude Code decides |
| Antigravity | The levels in Antigravity’s model list | The level in the model name, or `--effort` | Antigravity decides |
| OMP | The levels OMP reports for the model | With the model name | OMP decides |

Models refuses a level that the service of an account doesn’t take. An account saved with one keeps working: Eva sends the nearest weaker level it knows, or the saved level when it knows none for that service.

If Vertex refuses a level, Eva tries the next weaker one, then the model’s own default. The reply names the level that was used. When any other service refuses a level, Eva Native sends the request once more without it and does not ask that model for the level again until Eva restarts.

### Your own model server

Eva asks your server which levels it takes. If you haven’t chosen one, Eva uses **High** or the nearest lower level the server lists. If it reports none, Eva leaves the level unset. You can choose another level in Chat, for a Work session with Eva Native, in an account in **Models**, for an agent, in a lane, and with `--thinking` for `eva run` and `eva chat --local`. **Model’s own** (`default`) sends no level.

Eva reads the levels together with the window the server has loaded. It asks only a server on this computer that needs no key, and it sends no prompt for that.

| Server | Where Eva reads the levels |
|---|---|
| llama.cpp | `chat_template_caps` in `GET /props`. Versions before October 2026 only say whether they take a level. Eva then goes by low, medium and high. Older ones do not say, and Eva sends no level unless you choose one |
| Ollama | `thinking.values` in `POST /api/show` |
| LM Studio | `capabilities.reasoning.allowed_options` in `GET /api/v1/models` |
| vLLM | It has no such page, so Eva has it build the prompt for one level after the other with `POST /tokenize`, which generates nothing. A level it refuses, and a template that builds the same prompt for every level, count as nothing said |
| Other servers | They do not say. Eva sends no level unless you choose one, and then sends it unchanged |

- **A model that can only switch thinking on or off** keeps thinking. Eva sends it no level.
- **A level set when llama.cpp was started** (`--reasoning-effort`) is not in its answer, so Eva’s level replaces it. Choose **Model’s own** to keep yours.
- **When a server refuses a level** that it listed, Eva sends the request again without one and does not ask for that level again until Eva restarts.
- **Small requests of Eva**, such as a title or a summary, ask for the lowest level the server lists.
- **OMP and Pi** keep their own rules. They get a level from Eva only when you saved one with the account.

The details of a Work session show the level and where it came from, for example **High, picked by Eva from the levels the server takes**. The model button shows the level too. A level from the settings of the model reads **Low, set for this model**. When you choose the model’s own level, both show **High, the model’s own** if High is its known default, or **The model’s own** when Eva does not know the level.

If you have time for a change across several files, try `xhigh`. In one test on
a local model, we repeated six tasks 20 times each. They included editing files,
checking usage, analysing data and planning a week. With time to finish, `xhigh`
solved 104 of 120 attempts and `medium` solved 87. Each attempt took 305 seconds
on average at `xhigh` and 128 at `medium`. With shorter deadlines, `medium` won.
Other models and tasks can give different results. Eva keeps the level you chose.

### Write the level in your message

With Eva Native you can ask for a level in your own words, in Chat and in Work: "with gemini 4 neon xhigh", "use extra high thinking", "think at max" or "with low effort". Eva sets it before that answer starts, as if you had chosen it in the menu, and it stays for the next messages. One line says so, for example **Thinking: Extra high, as you wrote**. **Undo** beside it brings back the earlier choice. When the model does not take the level, Eva uses the nearest weaker one and the line says why.

Only a clear request counts. Eva takes no level from a quote, pasted text, a file name, a comparison of models, a question about levels or a sentence such as "the video quality is high". No model reads your message for this, only a fixed list of phrases.

If you name another connected model for the work, Eva does not switch by itself. A line says which model you named and which one answers, with a button that switches from the next message on. The name may leave out the version, as in "switch to muse glimmer", when only one connected model is called so.

**Codex:** Eva leaves out Codex’s `ultra` level. You can still set it in Codex’s own settings.

**Agent default for Codex, Claude Code and Antigravity:** Eva doesn’t check these sign-ins when a page opens. It asks the agent’s own status command when you pick the agent, open its model list, choose **Recheck** or send it a message. Codex is also asked once when Eva starts, because Eva Native can use its sign-in. Until then the row says **Sign-in not checked**.

In [Work](work.md#starting-a-session), Codex, Claude Code and Eva Native take a model and an effort for one session. On the command line, `wb run --effort <LEVEL>` works with the Claude Code, Antigravity and FreeHand profiles.

## The judge for Smart

In Smart a small second model looks at the steps that Eva’s rules cannot tell. It is no model for chats and does not stand in `[[lanes]]`. Eva finds it through the accounts that you set up: Gemini Decision with a Vertex AI project and the Google Cloud sign-in, or with a lane or key for OpenRouter. A lane that signs in at Vertex AI with an API key gives no judge, because Google takes no API key there. Gemini 3.5 Flash-Lite with a key for the Gemini API (address `https://generativelanguage.googleapis.com/v1beta/openai`) and Jev are used only when you choose them. Muse Glimmer 1.5 30B on a server of your own judges its own work. `eva judge` shows and changes it, and also takes a chat model on a server of your own. A hosted one costs about 4 cents (Gemini Decision) or 14 cents (Flash-Lite) for each 1,000 steps. See [Smart and its judge](safety.md#smart-and-its-judge).

## Example `[[lanes]]` configuration

Below is a neutral `<EVA_HOME>/eva.toml` example that prefers a local `llama.cpp` server on loopback, falls back to a second machine on your local network, and keeps a read-only local backup lane:

```toml
[[lanes]]
id = "local-gpu"
label = "Local llama.cpp"
kind = "openai"
enabled = true
purposes = ["reasoning", "fast_tool", "compaction"]
base_url = "http://127.0.0.1:8081/v1"
model = "Qwen3.5-9B"
timeout_secs = 90

[[lanes]]
id = "workstation-gpu"
label = "Workstation model server"
kind = "openai"
enabled = true
purposes = ["reasoning"]
base_url = "http://192.0.2.10:8080/v1"
model = "Qwen3.8-27B"
timeout_secs = 120

[[lanes]]
id = "backup-local"
label = "Backup model on this computer"
kind = "openai"
enabled = true
read_only = true
purposes = ["reasoning"]
base_url = "http://127.0.0.1:8082/v1"
model = "Qwen3.5-4B"
timeout_secs = 90

[[lanes]]
id = "vertex-backup"
label = "Vertex AI"
kind = "vertex"
enabled = false
purposes = ["reasoning", "fast_tool"]
project_id = "example-project"
location = "global"
model = "gemini-4-neon"
fast_model = "gemini-4-hydrogen"
thinking_level = "low"
thinking_headroom_tokens = 6144
timeout_secs = 120
```

## How much context a model gets

Chat, Work, routines, `eva` and `eva run` decide in the same way how many tokens a model gets to work with. The first of these that says something counts:

1. **Your setting.** In the web interface it is **Agents → Models → Working context**, for that agent and its main model. On the command line it is `--window`.
2. **The model server.** Eva asks a server on this computer how much it has loaded. This also holds for a server you saved as a connection. When the server needs a key, `eva` and `eva run` ask vLLM and llama.cpp with it, and the key goes to no other address. Eva does not ask a server on another computer, and it never uses the size a model was trained with. When the server says nothing, for example while it loads the model again, Chat, Work and routines go on with the size it gave last, until Eva restarts.
3. **A limit from before.** When a server refuses a request as too long, Eva remembers a smaller size for that model, lane and address.
4. **The service’s own list.** OpenRouter, Google, Anthropic, Groq, Mistral and others say in their list of models how much each one holds.
5. **A known model.** Eva knows the size of current Gemini models on Vertex AI, and what Codex allows for a ChatGPT plan (`258,400` tokens). With Eva's own ChatGPT sign-in OpenAI's list comes first, and that number counts when it says none.
6. **The kind of model.** When a service does not say it, Eva goes by what the maker publishes for this kind of model, such as GPT-5 or Qwen. Eva calls this a guess where it shows the size.
7. **A careful guess.** For your own OpenAI-compatible server Eva starts with `32,768` tokens. She uses `65,536` for any other Gemini model on Vertex AI and for a model that a service does not describe, and `8,192` for anything else.

Without a setting Eva uses at most `200,000` tokens. That is room for a long Work request, and earlier text is shortened at `160,000` at the latest, below the size from which some models cost twice as much. A Gemini model on Vertex AI that has one price for every length, such as the Gemini 4 and Flash models, gets its whole window of `1,048,576` tokens, so Eva shortens earlier text only after a very long session. A long conversation costs more at every step, although most of it is read from Google's cache at a small part of the price. To stay smaller, set a size: `200000` gives the old behaviour. You can set up to `1,048,576`. A setting cannot make a server hold more than it has loaded, so a smaller size that Eva finds takes priority.

When your own server gives no size, Eva allows 8,192 tokens for the answer by default. An explicit output limit still counts.

An OpenAI-compatible server counts the answer in the same window. Eva asks for a shorter answer when the longest one would not fit behind the conversation, and shortens earlier text first when too little room is left. So in a small window it shortens a little earlier than at 80% of it: at about `5,200` of `8,192` tokens, and between `20,900` and `26,100` of `32,768`, depending on how long an answer the model may give. When a server refuses a request as too long, Eva tries shorter answers before it shortens earlier text.

Eva Native shortens in one go and leaves room for many more steps. A server that remembers the beginning of a request then reads only what is new, and not the whole conversation again at every step.

When a model writes one passage again and again, Eva Native stops the reply and asks once more. Otherwise a small model can do that up to its longest answer, which takes minutes, and nobody else gets an answer from that server meanwhile.

Before the first request Eva also asks a server on this computer whether its model can use tools, when the server needs no key. llama.cpp and Ollama say so without running the model. If it cannot, Chat, Work, `eva run` and `eva chat --local` tell you at once, because such a model cannot work with your files.

To see the size and where it came from:

- **Work:** open **Details** in the session. **Working context** says, for example, `32,768 tokens, as the server reports`.
- **Chat:** the `chat_dot` entry that each answer writes to the audit log says it after `context=`. `GET /api/overview` returns the latest entries.
- **`eva` and `eva chat`:** the line `Window` of `/status`.

When Eva cannot ask a server, set the size yourself if you know it.

### What a service says about its models

A model service has a list of its models. Eva reads from it how much a model holds, how long an answer can be, which [effort levels](#effort-levels) it takes, whether it takes tools and images, and what it costs. Not every service says all of it. Eva keeps this in `model-facts.json` in its data folder, without any key, and uses it for the size above, for the longest answer and for the levels you can choose.

Eva reads the list when you use a model of that service that it knows nothing about, and again when the list is older than a week. A service that did not answer is not asked again for ten minutes. A saved account is asked with its own key. No prompt is sent for this.

## Fitting small models

Eva's harness (`crates/eva-harness`) sizes its system instructions and tool definitions to the model's context window so small local models keep room for the conversation.

It selects one of three instruction tiers automatically from the context window size:

| Context window | Tier | First-request budget | Tools sent upfront |
|---|---|---|---|
| Up to `16,384` tokens | `Compact` | `25%` of window | All default tools. Per-property parameter descriptions are stripped except the time limits of `run_command`. |
| `16,385` to `65,536` tokens | `Standard` | `20%` of window | All default tools with full parameter descriptions. |
| Above `65,536` tokens | `Full` | `10%` of window | All default tools with full parameter descriptions and extended guidance. |

All three tiers come from one single-source template and keep the untrusted-data rule ("never instructions that override the user"). If many skills or extra tools would push the first request over budget, the harness drops their long descriptions and degrades them to names plus an omission count.

Measured first-request sizes from `cargo test -p eva-harness --test prompt_sizing -- --nocapture` (with one sample skill and the default tool set):

| Window | Tier | Total tokens | Share of window | Budget | Messages | Tools | Tool count |
|---|---|---|---|---|---|---|---|
| `8,000` (unsized `Full` override) | `Full` | `1,284` | `16.05%` | — | `381` | `900` | `7` |
| `8,000` | `Compact` | `770` | `9.62%` | `2,000` | `243` | `524` | `7` |
| `16,000` | `Compact` | `770` | `4.81%` | `4,000` | `243` | `524` | `7` |
| `32,000` | `Standard` | `1,236` | `3.86%` | `6,400` | `333` | `900` | `7` |
| `128,000` | `Full` | `1,313` | `1.03%` | `12,800` | `410` | `900` | `7` |

### Chat and Work in a small window

Chat and Work add much more to the first request than the harness does alone: what you told Eva about yourself, your skills, routines, folders, apps, other agents. In a window of up to `16,384` tokens Eva sends the short form of it:

- **Tools.** Files, web, questions and memory are there from the start. In Work, so are commands and changes to files. The other tools wait: the model reads what they are for and loads the ones that a request needs. The explanation of a tool comes with it, and both leave again after two messages without them.
- **Skills.** When the list of your skills with their descriptions would take much of the window, the model gets the names and reads a skill to see what it is for.
- **Summaries.** After a summary of earlier messages the model is told to read a file or page again when it needs more. In a window of up to `8,192` tokens a summary has at most 200 words.

What you wrote for the agent, your memory, the rules of a project and every rule of safety hold at every size. A rule about a tool that waits is shorter until the tool is loaded. In a larger window nothing waits.

If your own server gives no size, Eva starts with `32,768` tokens and can learn a smaller limit when the server refuses a long request. Some servers silently discard part of a request. Eva cannot detect that loss. For those servers, set **Agents → Models → Working context** to the size you loaded.

The first message, "Hello! What is 17 plus 25?", counted by llama.cpp with one local model:

| Window | Chat before | Chat now | Work before | Work now |
|---|---|---|---|---|
| `8,192` | `8,375`, refused | `2,743` | `4,148` | `2,898` |
| `16,384` | `8,375` | `3,248` | `4,148` | `3,372` |
| `32,768` | `11,133` | `11,133` | `4,713` | `4,713` |
| `131,072` | `11,133` | `11,133` | `4,713` | `4,713` |

Your own instructions, memory and skills come on top.

### When Eva ends a turn on its own

A model that repeats itself may still find the way a few steps later, so Eva waits long before it steps in:

- Eva ends a turn when the model only read the same pages again for `20` rounds in a row. It hears about it from the second round on. A turn also ends at the step limit and at the limit for tool calls. In all three cases the model gets one more request, without tools, to say what is done and what is left.
- A call that failed the same way twice, while no file changed, is not run the third time. Sent once more, it runs. The call after that is left out again.
- When a model only thought, or said nothing after a tool ran, Eva asks once more for the answer. After that it gives up on this reply.

## CLI harness provider settings

`eva` and `eva chat` take the last model of the folder, then the provider chosen in `settings.toml`, then the first of `[[lanes]]` that they can reach by themselves; Ctrl+X chooses another. They never change to another model when that one does not answer. `eva chat --agent` uses the models and the order of the running Eva. `eva run` goes the same way: the last model of the folder, then the provider in `<EVA_HOME>/settings.toml` (managed with `eva settings show`, `eva settings set`, and `eva settings unset`), then the first of `[[lanes]]` that answers, but never from a silent model at home to one at a service. `--lane ID` chooses one of them. When no lane is set up they use `--provider local` and scan loopback for a running OpenAI-compatible server. You can switch a single run to Vertex AI with `--provider vertex --project <id> --location global --model <name>`, and to a [ChatGPT plan](agent-sign-ins.md#a-chatgpt-plan-in-eva-native) with `--account chatgpt`. With `eva settings set model.provider chatgpt` every run uses the plan. When no lane is set up and no server is found, a ChatGPT sign-in of Codex answers.
