# Eva

[![CI](https://github.com/jamesarslan/eva-agent-workspace/actions/workflows/ci.yml/badge.svg)](https://github.com/jamesarslan/eva-agent-workspace/actions/workflows/ci.yml)
[![Latest release](https://img.shields.io/github/v/release/jamesarslan/eva-agent-workspace?sort=semver&label=release)](https://github.com/jamesarslan/eva-agent-workspace/releases/latest)

**One workspace for your folders, models and coding agents.** Pick a project, choose a model and give the agent the tools it needs. Keep working from the browser or terminal.

Bring Codex, Claude Code or another [supported agent](docs/agent-sign-ins.md). The built-in Eva Native agent works with an API or a [local model](docs/local-models.md). Eva is written in Rust for **macOS, Linux and Windows** and released under the [MITNC-1.0 license](LICENSE).

<p align="center">
  <a href="https://jamesarslan.github.io/eva-agent-workspace/#inside-eva"><strong>Explore Eva</strong></a> &nbsp; · &nbsp;
  <a href="https://jamesarslan.github.io/eva-agent-workspace/demos/">38-second demo and sample projects</a> &nbsp; · &nbsp;
  <a href="https://jamesarslan.github.io/eva-agent-workspace/#watch-factory">Play Watch factory</a> &nbsp; · &nbsp;
  <a href="https://github.com/jamesarslan/eva-agent-workspace/releases/latest">Download</a> &nbsp; · &nbsp;
  <a href="#quick-start">Quick start</a> &nbsp; · &nbsp;
  <a href="docs/README.md">Docs</a> &nbsp; · &nbsp;
  <a href="CHANGELOG.md">What’s new in 0.24</a>
</p>

[![Eva Market with the Explore a project starter skill and public collections](docs/images/market-dark.png)](docs/agent-workspaces.md#install-and-clean-up-skills)

*Eva 0.24 with sample data. Explore twelve built-in skills or review a public skill before adding it to an agent.*

## Bring your setup

- **[Agents](docs/agent-workspaces.md)** starts with a role, skills and a folder. Give a specialist its own browser, choose how it remembers past work and decide when it should ask.
- **[Plan Work](docs/agent-workspaces.md#start-a-team-from-chat)** opens with `/team` in Chat. Review up to four jobs side by side with their project, account and permissions. Use `/remote` to supervise OMP on another computer.

- **[Models](docs/model-connections.md)** searches presets, provider names and exact model IDs. In an idle OMP session, switch the main model without reopening the folder.
- **[Chat](docs/web.md#eva-native-in-a-project)** can ask read-only workers to investigate a project. Review edits and commands in the same conversation.
- **[Work](docs/work.md#starting-a-session)** lets you change the main model and thinking level for a single session while keeping your preset’s other roles.
- **[Local models](docs/local-models.md)** connects to a server by port. You can also download a model and run it with llama.cpp.
- **[Tools](docs/plugins.md)** lets you choose which connected services an agent can use in a folder.
- **[Transfer setup](docs/model-connections.md#move-your-setup)** previews presets and account choices before import. Sign in on the destination computer to reconnect providers.

## Why Eva

You select Friday in a date filter. After a refresh, it says Thursday. Where did the day go?

| Where | What you can do |
| --- | --- |
| [Chat](docs/web.md) | Explore how time zones affect dates. Take a draft into Work to test the idea. |
| [Work](docs/work.md) | Give an agent a failing example. Review its requests and steer the fix. |
| [Build](docs/recipes.md) | Save a regression check in a project recipe for future runs. |
| [Watch](docs/web.md#watch-factory) | Follow the tests and open a waiting session to answer a question. |
| [Today](docs/today.md) | Find pending approvals and see which revision passed its checks. |

[Try the one-file fix](#try-a-one-file-fix) with a real agent, or [play the scripted demo](https://jamesarslan.github.io/eva-agent-workspace/#watch-factory) in your browser.

## Quick start

Download the [latest release](https://github.com/jamesarslan/eva-agent-workspace/releases/latest) for macOS (Apple silicon or Intel), Linux (ARM64 or x86-64) or Windows (x64). Verify it against `SHA256SUMS`. Unpack the archive and open a terminal in the extracted folder.

Bundles are **unsigned and unnotarized**. On macOS the installer clears quarantine on installed copies. To run directly from the archive, check the [macOS instructions](docs/release-bundles.md#installing-and-uninstalling-a-bundle) first.

### Try it without installing

| Terminal | Run from the unpacked folder |
| --- | --- |
| macOS or Linux | `./bin/eva try` |
| Windows PowerShell | `.\bin\eva.exe try` |

1. Keep the terminal open. Choose **Sign in with trial file** in the browser and select the `secrets.env` file at the printed path.
2. In a new **Chat** without a project, choose **Run offline checks**. Look for **3 of 3 passed**. This tests file edits, tool use and folder memory without a model or API key.
3. Put a practice project in the printed work folder. Add and select it in a new Chat. **Inspect project** identifies file types and can suggest a test command without running it.

Press **Ctrl+C** to stop. Each [trial](docs/setup-and-service.md#try-eva-without-installing-it) starts fresh at **Safe** without installing a service. The temporary folder remains on disk with your history and sign-in file. Keep it private.

### Install for regular use

Already using Eva? [Back up and upgrade](docs/maintenance.md) or [keep a second copy separate](docs/first-steps.md#installing-beside-another-eva).

On **macOS or Linux**, run `./install.sh`, follow its PATH instructions, then set up Eva.

```sh
eva setup
eva service status
```

If the service is stopped, run `eva service start`. Open the browser with `eva open`.

In **Windows PowerShell**, use the setup command printed by the installer. The default is shown below.

```powershell
.\install.ps1
& "$env:LOCALAPPDATA\Programs\Eva\eva.exe" setup
```

Follow the start and open commands printed by setup. To sign in, run `eva setup token --copy` and paste the token into your local browser. On Windows, use the same full path to `eva.exe` as above.

The installer checks `SHA256SUMS` and copies the shipped programs (including `eva-tray.exe` on Windows) to your personal bin folder without administrator access or downloads. `eva setup --dry-run` previews service setup, and `eva shortcut` creates a single-icon Windows system-tray launcher with no console popups.

<details>
<summary>Docker or Docker Compose</summary>

The published image supports `linux/amd64` and `linux/arm64`. Run it with a named data volume and a port bound to this computer.

```sh
docker pull ghcr.io/jamesarslan/eva-agent-workspace:latest
docker run -d --name eva -p 127.0.0.1:4310:4310 -v eva-data:/data \
  ghcr.io/jamesarslan/eva-agent-workspace:latest
docker exec -it eva eva connect
```

Alternatively, use the included [Compose file](docker-compose.yml).

```sh
git clone https://github.com/jamesarslan/eva-agent-workspace.git
cd eva-agent-workspace
docker compose pull eva
docker compose up -d
docker compose exec eva eva connect
```

Open `http://127.0.0.1:4310` on the host and paste the [one-time code](docs/server.md#eva-in-docker). The printed link can point inside Docker. See [Hosting](docs/hosting.md) for source builds and optional HTTPS, Ollama and web search profiles.

</details>

<details>
<summary>Build from source or preview the interface with sample data</summary>

Use a current stable Rust toolchain. Run these commands from the repository root.

```sh
cargo build --workspace --locked
target/debug/eva setup
target/debug/eva service status
```

If necessary, run `target/debug/eva service start`. Open the browser with `target/debug/eva open`.

For the sample workspace alone, run `cargo run -p eva-web --locked --example preview` and open `http://127.0.0.1:8787`. The preview uses example data and needs no account.

</details>

## Projects

A project is a folder on Eva’s computer. Choose **Work → Add project** or run `eva project add <folder>`. For [another drive on Windows](docs/projects.md#adding-a-folder-on-windows), right-click Eva in the tray and choose **Add project folder…**.

Choose **Start** beside a project to change the model, preset or access before you send a task. Clear **Remember settings for Quick start** to try a model once. Chat also works without a project.

### Try a one-file fix

You’ll need Node.js and [Oh-My-Pi (OMP)](docs/agent-setup.md). In [First steps](docs/first-steps.md), connect a model and choose OMP. You can skip plugins. Save this as `day.js` in an empty folder under your home directory.

```js
function dateLabel(timestamp) {
  return new Date(timestamp).toISOString().slice(0, 10)
}

const day = dateLabel("2026-03-06T00:30:00+09:00")
console.log(day)
if (day !== "2026-03-06") process.exitCode = 1
```

Run `node day.js` in that folder. It prints `2026-03-05` and exits with an error. At half past midnight on Friday in Tokyo, it’s still Thursday in UTC.

Add that folder as a project. In **Work → Start session**, choose the project, **OMP** and **Ask for everything**. Review the account before sending the task. A hosted model can receive the file and charge for the request.

> Read `day.js`. Fix only `dateLabel` so it preserves the calendar day written in the timestamp. Leave the check unchanged. Show me the changed line and explain why it works.

Review the edit, then run `node day.js` again. It should print `2026-03-06` and exit successfully. [Try this with your own bug report](docs/recipes.md#turn-a-bug-report-into-a-regression-test).

## What needs you?

Open **Today** or run `eva today`. **Needs you** links to the original question or approval. **Waiting** shows queued and paused runs. Open **Proofs** to inspect a revision and its checks.

![Today with sample approvals, questions, paused work and a live session](docs/images/today.png)

In Chat, enter `/watch-factory`. **Sessions** follows project activity. **Automation** shows local task lists, runs and factory plans. Choose **Play example** to explore the scripted review in **Map** or **Studio**.

<details>
<summary>Practice steering a session without touching a project</summary>

Choose **Today → Play demo**, select a running session and try **Steer** or **Interrupt**. The six practice sessions are scripted. In a real session, controls depend on the agent.

![The date filter practice session with a review question, recent activity and steering controls](docs/images/watch-factory.png)

</details>

## What it does

| Feature | How to use it |
| --- | --- |
| [Agents and models](docs/model-connections.md) | Choose an account for each agent. Pi supports Chat only. A named FreeHand account requires Turbo. Review any switch that shares chat history. |
| [Plugins](docs/plugins.md) | Connect tools through MCP. Choose access per agent and save an OMP tool selection for a project. |
| [Templates](docs/templates.md) | Pick from 30 starters or save your own in **Settings → General → Templates**. Type `/template` to preview one and insert it as a draft. |
| [Folder memory](docs/memory.md) | Opt in to keep a decision with one project. Preview which notes a future chat can use. |
| [Task lists](docs/factory-batches.md) | Queue 2–10 tasks on a local Autonomous factory in Turbo. A question, failed check or missing result stops the list. **Stop after current** skips the rest. |
| [Routines](docs/routines.md) | Run a saved request by hand, on a schedule or after a run. |
| [Messaging](docs/messaging.md) | Practice commands in Settings before connecting Telegram or WhatsApp Business for read-only conversations. |

## Safety levels

New installations start at **Safe**. The level applies across the computer. Chat and Work keep their own approval rules.

| Level | What happens in a coding run |
| --- | --- |
| **Safe** | Review the plan before building. Supported workers can then edit the work copy and run project checks. |
| **Balanced** | Work can start immediately. A reported risky command or protected change can pause the run for review. |
| **Turbo** | Workers can run commands as you, including deleting files, installing software and pushing changes. Use only on a machine you can afford to lose. |

Raise the level only at the host computer. Turbo needs explicit confirmation. A browser or phone can lower the level. For fewer prompts in one OMP session, see [hands-free edits and tests](docs/work.md#hands-free-edits-and-tests-for-one-session).

**Workers run as your user.** Eva preserves each agent’s permission checks. Workbench’s risky-command check depends on what workers report and cannot undo a command. [Read the safety rules](docs/safety.md).

[OS sandboxing in Work](docs/safety.md#per-project-os-sandbox) is opt-in per project. It uses Bubblewrap on Linux or Seatbelt on macOS. If enabled but unavailable, the session cannot start. Network access stays open.

## Sign-ins and keys

Eva serves one owner and normally listens on `127.0.0.1:4310`. For a phone or another computer, [set up remote access](docs/server.md).

- **[Agent sign-ins](docs/agent-sign-ins.md)** stay with each vendor’s unmodified command-line tool. Eva never reads, copies, proxies or stores subscription tokens.
- **API keys and plugin secrets** use the operating system’s credential vault. When no vault is reachable on a headless server, Eva uses an owner-only file at `<EVA_HOME>/plugin-secrets.json` (mode `0600`).
- **Remote models** can receive prompts, history, file contents and tool results. Providers set their own limits and charges. API billing is separate from subscriptions. Check [what leaves the computer](docs/privacy-and-security.md) before sharing a project.

## Recommended local model

We recommend [Qwen4-35B-A3B-Pi-Agent](https://huggingface.co/jamesarslan/Qwen4-35B-A3B-Pi-Agent-GGUF) for coding and tool use. **Eva’s author made this optional Apache-2.0 fine-tune.** The smallest suggested setup needs a 16 GB GPU plus about 11.5 GB of free system memory, or an Apple silicon Mac with at least 24 GB of memory.

Follow the [model guide](docs/recommended-local-model.md) to run `llama-server` with llama.cpp b12992 or newer. For a smaller machine, `eva recommend` suggests a model from the built-in catalog.

## Other computers over SSH

Add a host with `eva machines add <name> <user@host>`. Run `eva machines pair <name>` and follow its instructions, then `eva machines check <name>` to verify the connection. Eva uses [OpenSSH](docs/machines.md) and reports the negotiated key exchange.

## Not built yet

- **Native Windows OS sandbox.** Use a supported Linux or macOS host for sandboxed Work sessions.
- **Standalone desktop window.** Eva runs in a browser. `eva open --app` requests a separate browser window where supported.
- **Public phone app.** Use the web interface on mobile. The [iPhone app](docs/phone.md) is in private testing. There is no Android app.
- **Signed binaries and package store listings.** Use a release archive, Docker or source. Maintainers can start from a [packaging template](deploy/packaging/eva.rb).
- **Separate user accounts.** Everyone with the owner token has the same access.

## Documentation

Start with the [illustrated guide](https://jamesarslan.github.io/eva-agent-workspace/guide/) or browse the [full documentation index](docs/README.md).

- **Set up** · [Getting started](docs/getting-started.md) · [Setup and service](docs/setup-and-service.md) · [Agent setup](docs/agent-setup.md) · [Hosting](docs/hosting.md) · [Updates and backups](docs/maintenance.md)
- **Use Eva** · [Commands](docs/commands.md) · [Web interface](docs/web.md) · [Settings guide](docs/guide.md) · [Projects](docs/projects.md) · [Work sessions](docs/work.md) · [Import chats](docs/bringing-chats-along.md)
- **Extend Eva** · [Models and lanes](docs/models-and-lanes.md) · [Packs](docs/packs.md) · [Web reading](docs/web-reading.md) · [Measuring the harness](docs/measuring.md) · [Architecture](docs/architecture.md) · [Release bundles](docs/release-bundles.md)

## Repository layout

The [Cargo workspace](Cargo.toml) builds `eva` (CLI), `eva-d` (service and web interface), `wb` (Workbench) and `eva-evals` (agent evaluation).

<details>
<summary>All workspace crates and supporting directories</summary>

| Path | Role |
| --- | --- |
| `crates/eva-catalog` | Built-in model catalog and model file inspection. |
| `crates/eva-cli` | The `eva` command-line client. |
| `crates/eva-context` | Compact excerpts for long tool turns. |
| `crates/eva-control` | Live settings shared by `eva` and `wb`. |
| `crates/eva-daemon` | The `eva-d` service, API, Chat, Work, routines and runs. |
| `crates/eva-doctor` | Environment checks and suggested fixes. |
| `crates/eva-endpoints` | Model server discovery and connection checks. |
| `crates/eva-engines` | Local model engine selection, downloads and installation. |
| `crates/eva-evals` | Repeatable tasks for evaluating the agent and model. |
| `crates/eva-factory` | Project recipes, approval levels, limits and worker selection. |
| `crates/eva-hardware` | CPU, memory and GPU detection. |
| `crates/eva-harness` | Agent loop, tools, questions, checklists and session records. |
| `crates/eva-kits` | Project starters, FreeHand skills and slash commands. |
| `crates/eva-local` | Shared local API response types. |
| `crates/eva-lookaround` | Read-only project inspection and suggested checks. |
| `crates/eva-machines` | SSH identities, key exchange reports and port forwarding. |
| `crates/eva-mcp` | MCP client and server. |
| `crates/eva-model-vertex` | Gemini on Vertex AI using the vendor’s `gcloud` sign-in. |
| `crates/eva-packs` | Optional packs and hardware-aware installation plans. |
| `crates/eva-pair` | One-time sign-in codes and pairing links. |
| `crates/eva-plugins` | Plugin catalog, accounts, secrets and tool permissions. |
| `crates/eva-recommend` | Local model suggestions for a given computer. |
| `crates/eva-router` | Model selection and fallback order. |
| `crates/eva-sessions` | Read-only access to earlier agent sessions and exported chats. |
| `crates/eva-setup` | Setup, startup registration, side-by-side installs and removal. |
| `crates/eva-templates` | Chat starters, Work recipes and factory jobs. |
| `crates/eva-terminal` | Interactive terminal sessions, connection tickets and audit events. |
| `crates/eva-turns` | One agent turn with model fallback and read-only limits. |
| `crates/eva-web` | Embedded web interface and preview server. |
| `crates/eva-webtools` | Web page reading and optional search services. |
| `crates/eva-worklevel` | Computer-wide safety level and change history. |
| `crates/wb` | Workbench runner, watcher, scanner and terminal interface. |
| `crates/xtask` | Release bundle tooling. |
| `dist-notes/` | Installer scripts and instructions shipped with the binaries. |
| `deploy/` | Container, service and packaging files. |
| `.github/` | CI, release and Pages workflows, issue and pull request templates. |
| `docs/` | Documentation and screenshots. |
| `gates/` | Repository checks. |
| `site/` | Project site published with GitHub Pages. |

</details>

## How changes are checked

Run `gates/run.sh` before submitting a change. Look for `GATES PASSED`. The script builds the workspace, runs tests in isolation, scans for secrets and checks for private names when a local list exists. CI covers Linux, macOS and Windows plus a Linux release bundle.

See [AGENTS.md](AGENTS.md) for the working rules and [test coverage by feature](docs/parity.md) for the checks behind each capability.

## Community, security and license

- [Contribute a pull request](CONTRIBUTING.md) · [Code of conduct](CODE_OF_CONDUCT.md)
- [Report a vulnerability privately](SECURITY.md)
- [MITNC-1.0 license](LICENSE)
