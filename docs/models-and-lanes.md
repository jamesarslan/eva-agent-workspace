# Models and lanes

For **OMP** or **FreeHand** with an OpenRouter Free account, see [Use a named account](model-connections.md). You can try it with one file and no local model.

Eva separates local model selection (`eva recommend`, `eva models`, `eva serve`, `eva endpoints` — see [Local models](local-models.md)) from how the background service `eva-d` routes chat and background work across one or more model backends (`eva-router` and `eva-turns`).

## Gemini on Google Vertex AI

Open **Models → Add account or provider → Google Vertex AI** for setup instructions. Google Cloud bills this usage separately from a Gemini or ChatGPT subscription. If you already use [Vertex through OMP](agent-sign-ins.md#use-omp-with-chatgpt-or-vertex), you can keep using OMP without adding an Eva Native model.

For **Eva Native**, use a [Google Cloud project with billing and the Vertex AI API enabled](https://docs.cloud.google.com/gemini/platform/models/start/gcp-auth). The operating system user running Eva needs the Google Cloud CLI on its path and working Application Default Credentials (ADC). A regular `gcloud auth login` is separate. If ADC already works, keep it. Otherwise, [`gcloud auth application-default login`](https://docs.cloud.google.com/sdk/gcloud/reference/auth/application-default/login) on the Eva host replaces the previous local ADC sign-in for that user and can affect other apps.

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

**ADC available** means the sign-in check succeeded. It does not confirm access to that model, permission to charge the project or remaining quota. If the check fails, verify the host user, Google Cloud CLI and project before changing an existing sign-in.

Choose **Set as default** in Models to put Vertex first in Eva Native’s model order. Review the change before confirming. This clears the preferred agent sign-in, the shared default account and local agent defaults using that account. Different agent choices, saved project choices and the OMP Work preset stay in place. If the first model fails, another model in the order may receive the request. To use just one model for a Work session, choose that model explicitly under **Eva Native**.

## Chat engine and chat modes

`eva-d` supports **Eva Native**, **Microsoft FreeHand**, connected CLI agents, and `classic` mode, controlled by `chat_engine` in `<EVA_HOME>/eva.toml` or switched live from Chat and Settings (`PUT /api/settings/harness`, persisted immediately without a restart):

- **`harness` (Eva Native)** (written by `eva setup` on new installs): runs chat turns through `eva-turns` and `eva-harness`. Agents can read files, read web pages, use starter-kit skills, ask structured clarifying questions (`ask_user`), track checklists (`update_todo`), deliver rendered images inline (`send_file`), use saved MCP plugins (with automatic loading in `use_plugin_tool`), and ask before running commands or unapproved plugin tools.
- **`freehand`**: drives **Microsoft FreeHand** (`freehand acp` over stdio primary, `-p - --json` NDJSON fallback) with Eva's embedded skills, slash commands, `pre_bash` safety hook, and MCP server.
- **`omp`, `claude`, `codex`, `agy`**: drives the installed vendor CLI (`omp`, `claude`, `codex`, or `agy`) directly using safe flags only (plan mode passes read-only/plan flags; permission-skip flags are never passed), streaming progress and normalizing structured question prompts into Web Chat cards.
- **`classic`** (default when `chat_engine` is omitted from an older `eva.toml`): sends chat messages straight through `eva-router` to the first answering `[[lanes]]` entry and saves the reply, without harness tools, approval cards, or starter-kit skills.

Every interactive chat engine supports four **chat modes** (`chat_mode`, switchable right above the composer):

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

Right above the Chat composer (and in **Settings → Chat harness and connected agents**), Eva lists every chat-capable agent installed on the server (`Eva Native`, `FreeHand`, `Oh-My-Pi (OMP)`, `Claude Code`, `Codex CLI`, and `Antigravity`) with a live readiness dot and a one-click **Web Terminal** sign-in link whenever a CLI agent needs authentication.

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

## Change the order while Eva runs

The file sets the starting order. You can change the order Eva uses while she runs, without editing the file and without a restart:

- **Web interface**: Settings, "Models Eva uses, in order". "Use first" makes a model answer first, "Move up" and "Move down" change its place, "Leave out" skips it for now and "Bring back" uses it again. "Back to the order in the file" forgets your choice.
- **iPhone app**: the "Models, in order" screen has the same buttons.
- **Command line**: on the computer Eva runs on, `eva lanes order`, `eva lanes use <name>`, `eva lanes skip <name>`, `eva lanes unskip <name>` and `eva lanes order --reset` (see [Commands](commands.md#eva-lanes)). `wb order` does the same.

What to expect:

- The change counts from the next chat message, routine run or note summary. A reply that is already being written finishes with the model it started with.
- Eva keeps your choice when she restarts. It sits on top of the file: models you did not place keep the file's order after the ones you placed.
- A model that is switched off in the file (`enabled = false`) stays off whatever you choose. Switch it on with `eva lanes on <name>` and restart Eva.
- Eva refuses a change that would leave no model switched on.
- If you later remove a model from the file, Eva ignores it in your saved order.
- `eva lanes move`, `eva lanes on` and `eva lanes off` still change the file itself, and only take effect after a restart.

Not covered: when Eva looks something up live with the omp helper (`omp_subagent.rs`), that helper tries its own fixed list of omp presets in a fixed order. Changing the order here does not change that list.

## Read-only backup lanes and moving to the next lane

A lane can be marked `read_only = true` in `eva.toml` so it acts as a safe fallback when your primary lane is unreachable or offline.

In `crates/eva-turns` (used by `eva-d` when `chat_engine = "harness"` is set in `eva.toml`; see [Architecture](architecture.md)):

- **Read-only tool enforcement**: When `read_only = true` on the answering lane, `effective_role` narrows the agent's `ToolRole` to `ToolRole::ReadOnly` regardless of what role the turn requested. Only read-only tools (reading files, listing folders, searching, reading skills) are offered to the model — it cannot write or edit files, run commands, or send anything.
- **Note under the answer**: When a read-only lane answers a turn, Eva attaches a `backup_model` notice under the answer in plain words:

  > This answer came from `<label>`. It can look things up but cannot start work or send anything, so those steps wait for you.

  If the lane's `label` is blank or `"Backup model on this computer"`, `<label>` is shown as `"the backup model on this computer"`.
- **Moving to the next lane**: As Eva tries lanes in order, it emits structured lane events (`lane_started`, `lane_failed`, and `lane_changed`) so the user can see which lane is answering and why Eva moved to the next one. Failover only happens if a lane fails **before** producing output; once a lane has started streaming output, Eva does not silently retry the turn on a different lane.

## Supported lane kinds

Each `[[lanes]]` entry sets `kind` to one of three values:

| `kind` | Protocol | Key fields |
|---|---|---|
| `"openai"` | OpenAI-compatible HTTP chat completions server (such as `llama.cpp` or Ollama) | `base_url`, `model`, optional `api_key` |
| `"vertex"` | Google Vertex AI Gemini using the machine's `gcloud` ADC sign-in | `project_id`, `location`, `model`, `fast_model` |
| `"cli"` | Command-line model tool run as a subprocess with prompt on stdin | `bin`, `args`, `preset`, `probe_bin` |

Common fields supported on every lane:

- `id`: stable identifier reported in logs and health status.
- `label`: plain name shown in progress messages and backup-model notes.
- `enabled`: `true` by default; set to `false` to keep a lane configured without using it.
- `purposes`: list of `"reasoning"`, `"fast_tool"`, `"compaction"`, or omitted/`[]` for all.
- `read_only`: whether this lane is restricted to read-only work (`false` by default).
- `timeout_secs`: request timeout in seconds.
- `max_output_tokens`: optional cap on answer length for this lane.
- `thinking_headroom_tokens`: extra output token room added for model thinking. `"vertex"` lanes use `6144` by default. `"openai"` lanes use `0` by default; set it for a local model that thinks before it answers, because local servers count thinking against the output limit.
- `thinking_level`: thinking budget hint for `"vertex"` lanes (`"low"`, `"medium"`, `"high"`, or `""` for model default).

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

## Fitting small models

Eva's harness (`crates/eva-harness`) sizes its system instructions and tool definitions to the model's context window so small local models keep room for the conversation.

It selects one of three instruction tiers automatically from the context window size:

| Context window | Tier | First-request budget | Tools sent upfront |
|---|---|---|---|
| Up to `16,384` tokens | `Compact` | `25%` of window | Core tools (`read_file`, `edit_file`, `list_dir`, `search_files`) plus `load_tools`. Per-property parameter descriptions are stripped, and `write_file` / `run_command` are deferred until the model calls `load_tools`. |
| `16,385` to `65,536` tokens | `Standard` | `20%` of window | All default tools with full parameter descriptions. |
| Above `65,536` tokens | `Full` | `10%` of window | All default tools with full parameter descriptions and extended guidance. |

All three tiers come from one single-source template and keep the untrusted-data rule ("never instructions that override the user"). If many skills or extra tools would push the first request over budget, the harness drops their long descriptions and degrades them to names plus an omission count.

Measured first-request sizes from `cargo test -p eva-harness --test prompt_sizing -- --nocapture` (with one sample skill and the default tool set):

| Window | Tier | Total tokens | Share of window | Budget | Messages | Tools | Tool count |
|---|---|---|---|---|---|---|---|
| `8,000` (unsized `Full` override) | `Full` | `1,060` | `13.25%` | — | `294` | `763` | `7` |
| `8,000` | `Compact` | `536` | `6.70%` | `2,000` | `170` | `363` | `6` |
| `16,000` | `Compact` | `536` | `3.35%` | `4,000` | `170` | `363` | `6` |
| `32,000` | `Standard` | `1,012` | `3.16%` | `6,400` | `246` | `763` | `7` |
| `128,000` | `Full` | `1,089` | `0.85%` | `12,800` | `323` | `763` | `7` |

## CLI harness provider settings

`eva chat` and `eva run` read `<EVA_HOME>/settings.toml` (managed with `eva settings show`, `eva settings set`, and `eva settings unset`) rather than `eva.toml`'s `[[lanes]]`. By default they use `--provider local` and scan loopback for a running OpenAI-compatible server. You can switch a single run to Vertex AI with `--provider vertex --project <id> --location global --model <name>`.
