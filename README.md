<p align="center">
  <a href="https://jamesarslan.github.io/eva-agent-workspace/#watch-factory"><img src="site/assets/social-preview.png" width="100%" alt="Eva runs coding agents on your computer. Play the interactive Watch factory demo."></a>
</p>

<p align="center">
  <a href="https://jamesarslan.github.io/eva-agent-workspace/#watch-factory"><strong>Try the demo</strong></a> &nbsp; · &nbsp;
  <a href="https://github.com/jamesarslan/eva-agent-workspace/releases/latest">Download Eva</a> &nbsp; · &nbsp;
  <a href="https://jamesarslan.github.io/eva-agent-workspace/guide/">Install</a> &nbsp; · &nbsp;
  <a href="docs/README.md">Docs</a> &nbsp; · &nbsp;
  <a href="CHANGELOG.md">Changelog</a>
</p>

# Eva

Eva runs coding agents on your computer. Close the tab while a test runs, pick up the session from your phone and review the change before you merge it. Eva is written in Rust and available for Linux, macOS and Windows under the [MIT license](LICENSE).

[![CI](https://github.com/jamesarslan/eva-agent-workspace/actions/workflows/ci.yml/badge.svg)](https://github.com/jamesarslan/eva-agent-workspace/actions/workflows/ci.yml)
[![Latest release](https://img.shields.io/github/v/release/jamesarslan/eva-agent-workspace?sort=semver&label=release)](https://github.com/jamesarslan/eva-agent-workspace/releases/latest)

## Why Eva

| Space | Try it with a bug report |
| --- | --- |
| [Chat](docs/web.md) | “I choose Friday, but after a refresh I see Thursday. Where does the filter change the date?” |
| [Work](docs/work.md) | Start a session in the project. Ask the agent to reproduce the error, then queue a leap day check. |
| [Build](docs/web.md) | Save the check for the next run. Inspect the test result and the change in its own Git worktree. |

## What needs you?

Open [Today](docs/today.md) or type `eva today` in a terminal. Follow a question back to its chat, review a paused run or see which revision passed its checks. Choose **Start here** to open Today first in this browser.

![Today with sample requests, live sessions and task shortcuts](docs/images/today.png)

Try `/settings Open Today first` in Chat. [The settings guide](docs/guide.md) works in English and Swedish before you connect a model. Review the change and choose whether to save it in this browser.

Keep **Agent default** for your usual setup or [connect an agent account](docs/agent-sign-ins.md) in Models. Choose who answers the next message and review a switch before sharing chat history. For an OpenRouter Free account, [try one file in Work](docs/model-connections.md). The provider receives your prompts and tool results.

Start with a [bug report, meeting recap or release check](docs/recipes.md), or [draft a skill from two examples](docs/templates.md#a-first-run-in-english-or-swedish). Eva includes [30 templates](docs/templates.md). Save your own under **Settings → General → Templates** and type `/template` to reuse one. To follow work as it happens, type `/watch-factory` in Chat. [Play the sample](https://jamesarslan.github.io/eva-agent-workspace/#watch-factory) without installing Eva.

## Quick start

**Release bundle.** Download the archive for your system from the [releases page](https://github.com/jamesarslan/eva-agent-workspace/releases), then:

```sh
# Linux or macOS
tar -xzf eva-*.tar.gz
cd eva-*/
./install.sh
```

Follow the installer's PATH instructions, then run `eva setup` and `eva service status`. If the service is stopped, run `eva service start`. Open Eva with `eva open`.

```powershell
# Windows (PowerShell)
Expand-Archive eva-*-windows-x86_64.zip .
cd eva-*-windows-x86_64
.\install.ps1
& "$env:LOCALAPPDATA\Programs\Eva\eva.exe" setup
```

On Windows, follow the start and open commands that setup prints. If you chose a different install folder, use the exact setup command from the installer. To [try Eva beside an existing install](docs/first-steps.md#installing-beside-another-eva), select a new data folder before setup.

The install script checks `SHA256SUMS`, copies `eva`, `eva-d`, `wb` and `eva-evals` into your own bin folder (`~/.local/bin`, or `%LOCALAPPDATA%\Programs\Eva`), never uses `sudo`, and downloads nothing. `eva setup --dry-run` shows every setup step before anything changes. When the browser asks for your sign-in token, run `eva setup token --copy`.

**Docker.** Each release publishes an image for `linux/amd64` and `linux/arm64` at `ghcr.io/jamesarslan/eva-agent-workspace`. To run it on its own:

```sh
docker pull ghcr.io/jamesarslan/eva-agent-workspace:latest
docker run -d --name eva -p 127.0.0.1:4310:4310 -v eva-data:/data \
  ghcr.io/jamesarslan/eva-agent-workspace:latest
docker exec -it eva eva connect
```

Or with Docker Compose, which uses the same published image:

```sh
git clone https://github.com/jamesarslan/eva-agent-workspace.git
cd eva-agent-workspace
docker compose pull eva
docker compose up -d
```

To build the image from your copy of the source instead, run `docker compose up -d --build`.

Either way `eva-d` listens on `127.0.0.1:4310` with its data in the named volume `eva-data`, and generates its sign-in token on first start (with Compose, request a one-time sign-in code with `docker compose exec eva eva connect`). Optional Compose profiles add HTTPS (`--profile tls`), a local Ollama (`--profile local-llm`) and page reading (`--profile web-search`); see [docs/hosting.md](docs/hosting.md).

**From source** (needs a current stable Rust toolchain):

```sh
cargo build --workspace --locked
target/debug/eva setup
target/debug/eva service status
```

If the service is stopped, run `target/debug/eva service start`. Open Eva with `target/debug/eva open`.

Then follow [First steps](docs/first-steps.md) to pick who answers: a pack, a local model, or a model service you already use. To look around with neutral sample data first, run `cargo run -p eva-web --example preview` and open `http://127.0.0.1:8787`.

## Safety levels

You choose one level for the whole computer at setup. It covers every worker Eva starts.

| A worker may, without asking you… | Safe: *Eva asks first* | Balanced: *Eva works, and stops at risky steps* | Turbo: *Workers can change or delete files without asking.* |
|---|---|---|---|
| Start building | After it plans and you say go | Yes | Yes |
| Edit files in the project's work copy | After your go-ahead | Yes | Yes |
| Run the project's own checks | Yes | Yes | Yes |
| Run other commands | No | Yes, unless the step is risky | Any command your account can run |
| Delete outside the work copy, force-push, install software, change protected files | No | Stops and asks | Yes |

- **Turbo is for a machine you can afford to lose.** A higher level can only be switched on at the computer itself (`eva level turbo`, with a typed confirmation). A phone or browser can only lower the level.
- **Honest limits.** OS sandboxing is **opt-in per project** (off by default): Linux uses Bubblewrap (`bwrap`) and macOS uses Seatbelt (`sandbox-exec`), failing closed if enabled where unavailable (including on native Windows). With sandbox off, workers run as your user account. The risky-step check reads what workers report. Eva never passes the agent tools' own "dangerously skip" flags.

More in [docs/safety.md](docs/safety.md).

## Projects

A folder is a project. Add it once with `eva project add <folder>` (or `--sandbox` to enable OS sandboxing on Linux/macOS): its chats are grouped under it in Chat, its live sessions appear in **Work**, and runs a chat in the project starts go to that folder too.

## What it does

- **[Work sessions](docs/work.md)** keep OMP, FreeHand, Claude Code and Codex working on the host. Preview the current task and queue from your project list. Open a session to steer it or review a request. Available controls depend on the tool.
- **[Repeatable runs](docs/web.md)** start with `eva look <folder>`. Save a recipe and at least one check using `eva factory new`. Review the branch and its evidence before merging.
- **[Task lists](docs/factory-batches.md)** run two to ten reviewed tasks on one local Autonomous factory in Turbo. A failed check, missing evidence or open question stops the list.
- **[Messaging](docs/messaging.md)** lets you choose an assistant, ask about a project or switch chats from Telegram or WhatsApp Business. Try **Settings → Messaging → Practice commands** without connecting a phone.
- **[Web Terminal](docs/web.md)** gives the signed-in owner a terminal on the host when enabled. Outside agents can be previewed only when Eva can verify their pane.
- **[Tools](docs/plugins.md)** connect through MCP. [Routines](docs/routines.md) run saved requests by hand, on a schedule or after a run. [Packs](docs/packs.md) add optional capabilities.
- **[Local models](docs/local-models.md)** can run on a server you already operate. Cloud models may receive prompts and project context. Check [what leaves the machine](docs/privacy-and-security.md).

<details>
<summary>See the web interface with sample data</summary>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/chat-dark.png">
  <img alt="A sample Eva conversation waiting for an approval" src="docs/images/chat-light.png">
</picture>

![Watch factory with six sample sessions](docs/images/watch-factory.png)

</details>

## Recommended local model

For agent work on your own computer we recommend Qwen4-35B-A3B-Pi-Agent, an Apache-2.0 fine-tune of Qwen4-35B-A3B for coding agents and tool calling. Disclosure: it is a fine-tune made by Eva's author. It needs a graphics card with 16 GB of memory or more (or an Apple silicon Mac with 24 GB or more) and llama.cpp b12992 or newer. You download it from Hugging Face ([`jamesarslan/Qwen4-35B-A3B-Pi-Agent-GGUF`](https://huggingface.co/jamesarslan/Qwen4-35B-A3B-Pi-Agent-GGUF)), start `llama-server` on `127.0.0.1`, and add it with `eva lanes add`; a model service or a command-line tool can stay behind it as a backup. [docs/recommended-local-model.md](docs/recommended-local-model.md) has the file for each kind of hardware and the exact commands. On a smaller computer, `eva recommend` suggests a model from Eva's built-in catalog.

## Sign-ins and keys

Vendor command-line tools (such as Claude Code, Codex, FreeHand, Antigravity and `gcloud`) keep their own sign-ins on the machine. Eva runs those tools directly and does not read, copy, proxy or store vendor subscription tokens.

API keys and plugin secrets go into your operating system's credential vault (Secret Service on Linux, Keychain on macOS, Credential Manager on Windows), with an owner-only (`mode 0600`) `<EVA_HOME>/plugin-secrets.json` fallback on headless servers where no system vault is available. By default `eva-d` binds to `127.0.0.1:4310`, and nothing is sent off your computer until you configure a remote model lane, an SSH machine or an optional connector. See [docs/privacy-and-security.md](docs/privacy-and-security.md).

## Other computers over SSH

Attach another computer with `eva machines add <name> <user@host>`, pair keys with `eva machines pair <name>`, and check the connection with `eva machines check <name>`. "Protected against future quantum computers" means OpenSSH negotiated `mlkem768x25519-sha256` or `sntrup761x25519-sha512`; `eva machines require-pq <name> on` refuses anything else. Eva implements no cryptography of its own. See [docs/machines.md](docs/machines.md).

## Not built yet

- **Native Windows OS sandbox**: opt-in per-project OS sandboxing uses Linux Bubblewrap (`bwrap`) or macOS Seatbelt (`sandbox-exec`) and fails closed on native Windows (use WSL2 or Linux for sandboxed projects). When sandbox is left off (the default), workers run as your user account.
- **Desktop app window**: the web interface runs in your browser; there is no standalone desktop window.
- **Public phone app**. The native iPhone app is in private testing. It is not on the App Store, and there is no Android app. On any phone, the web interface works in the browser at phone width. Connecting a phone that has the app is described in [docs/phone.md](docs/phone.md).
- **System packages**: there are no published `.deb`, `.rpm`, `.dmg`, `.pkg` or `.msi` packages, and no Homebrew, Scoop or winget listing. Templates live in `deploy/packaging/` (for example [`eva.rb`](deploy/packaging/eva.rb)) but are not published.
- **Signed binaries**: release bundles are not code-signed or notarized. On macOS, `install.sh` clears the download quarantine mark on the copies it installs.
- **Sign-in for more than one person**: `eva-d` uses a single bearer token for one owner; multi-user accounts and per-user permissions do not exist.

## Documentation

See [docs/README.md](docs/README.md) for the full index, or jump straight to a page:

- [First steps](docs/first-steps.md): from the unpacked bundle to your first answer.
- [Getting started](docs/getting-started.md): install from a release bundle or source, setup, the web interface, packs and chat.
- [Setup and service](docs/setup-and-service.md): what `eva setup` does, `eva service`, installing beside another Eva, and removal.
- [Safety](docs/safety.md): safety levels, what asks first, and what `eva doctor` checks.
- [Privacy and security](docs/privacy-and-security.md): where data lives and what leaves the computer.
- [Hosting](docs/hosting.md): Docker Compose profiles, systemd, Caddy, VPS and cloud.
- [Maintenance](docs/maintenance.md): update checks, upgrades, rollback and backups.
- [Commands](docs/commands.md): every `eva` subcommand.
- [Web interface](docs/web.md): every view, with screenshots.
- [Run Eva on a server](docs/server.md): `eva setup --server`, `eva connect` and a one-time link for the browser on your laptop.
- [Projects](docs/projects.md): folders that chats belong to, which folders are allowed, and what a chat in a project does.
- [Work sessions](docs/work.md): a coding tool working live in a project, trust modes, approvals, resuming after a restart, and the project sandbox.
- [Machines](docs/machines.md), [Local models](docs/local-models.md), [Recommended local model](docs/recommended-local-model.md), [Models and lanes](docs/models-and-lanes.md), [Routines](docs/routines.md), [Packs](docs/packs.md), [Plugins](docs/plugins.md), [Web reading](docs/web-reading.md), [Bringing chats along](docs/bringing-chats-along.md).
- [Measuring the harness](docs/measuring.md), [Architecture](docs/architecture.md), [Release bundles](docs/release-bundles.md), [Brand and logo](docs/brand.md).

## Repository layout

The workspace crates are listed in `Cargo.toml`:

| Path | Role |
|---|---|
| `crates/eva-catalog` | Reads and validates the built-in model catalog and inspects model files on disk. |
| `crates/eva-cli` | The `eva` command-line binary. |
| `crates/eva-control` | Changes the running Eva from the command line (the model order and who does the work for new runs), shared by `eva` and `wb`. |
| `crates/eva-daemon` | The background service `eva-d` (HTTP/WS API, embedded web UI, multi-agent chat, FreeHand harness, MCP server, artifacts, Web Terminal routes, router, routines, runs). |
| `crates/eva-doctor` | Independent environment health checks (`id`, `title`, `status`, `detail`, `fix`). |
| `crates/eva-endpoints` | Finds and checks running model servers on loopback or a given address. |
| `crates/eva-engines` | Selects, downloads, verifies, and installs local model server builds. |
| `crates/eva-evals` | Repeatable set of small tasks that measures how well Eva's harness works with a given model. |
| `crates/eva-factory` | Saved code factory recipes, autonomy levels, folder trust, run limits, and `wb` engine mapping. |
| `crates/eva-hardware` | Detects local CPU, RAM, and GPU hardware and classifies model memory fit. |
| `crates/eva-harness` | Agent loop that lets a model work on a task with tools, structured questions (`ask_user`), checklists (`update_todo`), context-sized prompts, and saved sessions. |
| `crates/eva-kits` | Project starter kits checked and planned before writing files, plus embedded Microsoft FreeHand skills and slash commands. |
| `crates/eva-local` | Shared JSON response shapes for `/api/local/*` across interfaces. |
| `crates/eva-lookaround` | Read-only survey of a code folder: languages, build tools, CI commands, agent rules, risks, and proposed checks (`eva look`). |
| `crates/eva-machines` | SSH machine identities, remote system detection, key exchange reporting, and loopback forwards. |
| `crates/eva-mcp` | MCP client and server (`stdio` and Streamable HTTP) connecting plugin servers to `eva-harness` and exposing Eva workspace tools over MCP. |
| `crates/eva-model-vertex` | Gemini on Vertex AI client for the harness using the vendor `gcloud` sign-in. |
| `crates/eva-packs` | Five optional use-case packs planned for your hardware and fetched only when you choose them. |
| `crates/eva-pair` | Connecting a phone or a browser on another computer: one-time codes, the addresses that reach this computer, the phone's pairing link and its QR code, and the browser's link. |
| `crates/eva-plugins` | MCP plugin catalog, named accounts, OS vault and headless fallback secret storage, `allowed_tools`, harness enablement, and launch planning. |
| `crates/eva-recommend` | Pure model recommendation for a given hardware description. |
| `crates/eva-router` | Chooses a model lane for each request and fails over in order. |
| `crates/eva-sessions` | Read-only reader for earlier sessions from other agent tools and ChatGPT/Claude exports. |
| `crates/eva-setup` | First-time setup, per-user start-up unit registration, side-by-side detection, and removal plans. |
| `crates/eva-templates` | Template gallery: chat starters, work recipes, and code factory jobs. |
| `crates/eva-terminal` | Interactive PTY terminal sessions, single-use WebSocket attach tickets, environment sanitization, audit events, and safe quick-command presets. |
| `crates/eva-turns` | Runs one harness turn over configured model lanes with read-only backup lane enforcement and failover events. |
| `crates/eva-web` | Embedded static web interface assets and loopback preview server. |
| `crates/eva-webtools` | Built-in HTML-to-Markdown web page reader, SSRF address checks, and optional Firecrawl-compatible search/reader tools. |
| `crates/eva-worklevel` | The computer-wide safety level (Safe, Balanced, Turbo), the file it lives in, and its change history. |
| `crates/wb` | The `wb` command-line tool for worktree runs, watcher, security scanner, and TUI. |
| `crates/xtask` | Build helper for deterministic release bundles (`dist`, `dist --check`, `sizes`). |
| `dist-notes/` | `install.sh`, `install.ps1`, and `README.txt` packaged inside release bundles. |
| `deploy/` | Docker entrypoint, systemd unit, Caddy, Cloudflare Tunnel, cloud templates, and packaging templates. |
| `.github/` | CI, release and project-page workflows, issue and pull request templates. |
| `docs/` | Documentation and screenshots. |
| `gates/` | The repository gate runner (`gates/run.sh`). |
| `site/` | The static project page published with GitHub Pages. |

## How changes are checked

Run `gates/run.sh` before calling any change done:

```sh
gates/run.sh
```

It runs four checks against isolated temporary folders (`USERPROFILE` and `EVA_HOME`): workspace build (`cargo build --workspace --locked`), workspace tests (`cargo test --workspace --locked`), secret scan (`wb scan .`), and a private-names check against a list kept outside the repository (skipped when there is no such list on your computer). A run passes when it ends with `GATES PASSED`. Changes arrive as pull requests; CI runs the same build, tests and secret scan on Linux, macOS and Windows, and builds and checks a Linux release bundle. Contributor rules are in [AGENTS.md](AGENTS.md) and [CONTRIBUTING.md](CONTRIBUTING.md).

## Community, security and license

- **Contributing**: see [CONTRIBUTING.md](CONTRIBUTING.md) and [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md).
- **Security**: report vulnerabilities privately as described in [SECURITY.md](SECURITY.md).
- **License**: [MIT](LICENSE).
