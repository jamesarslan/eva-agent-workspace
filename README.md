<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="brand/eva-mark-light.svg">
    <source media="(prefers-color-scheme: light)" srcset="brand/eva-mark.svg">
    <img alt="Eva" src="brand/eva-mark.svg" width="96">
  </picture>
</p>

<h1 align="center">Eva</h1>

<p align="center">
  <strong>A private AI workspace that runs on your own computer.</strong><br>
  Coding agents such as Claude Code and Codex do real work as checked, repeatable jobs on machines you own, and ask you, in a browser or on your phone, wherever your safety level says they must.
</p>

<p align="center">
  <a href="https://github.com/jamesarslan/eva-agent-workspace/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/jamesarslan/eva-agent-workspace/actions/workflows/ci.yml/badge.svg"></a>
  <a href="https://github.com/jamesarslan/eva-agent-workspace/releases/latest"><img alt="Latest release" src="https://img.shields.io/github/v/release/jamesarslan/eva-agent-workspace?sort=semver&amp;label=release&amp;color=38bdf8"></a>
  <a href="LICENSE"><img alt="License: MIT" src="https://img.shields.io/badge/license-MIT-38bdf8"></a>
</p>

<p align="center">
  <a href="https://jamesarslan.github.io/eva-agent-workspace/"><img alt="A short looping animation of Eva: installing it from a release bundle, approving a run that paused for a decision, and a factory run that has finished." src="docs/images/eva-loop.webp"></a>
</p>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/chat-dark.png">
  <img alt="Eva's web interface, Chat view, with sample data: a paused Workbench run in demo-repo waits for a decision, with its check result and Approve and Deny buttons." src="docs/images/chat-light.png">
</picture>

## Why Eva

- **Your machines, your data.** A small server (`eva-d`) listens on `127.0.0.1` by default. Chats, runs and approvals stay in one data folder; keys go into your operating system's credential vault.
- **Agents as checked jobs.** A *factory* turns a code folder into a repeatable recipe: a worker does the task in its own Git worktree, your project's checks decide, and the work waits on its own branch.
- **You set how far they go.** Three safety levels, from "asks first" to "never asks", and the highest can only be switched on at the computer itself.
- **Your sign-ins stay yours.** Eva runs each vendor's own command-line tool with the sign-in already on the machine. It never reads, copies or stores those tokens.

Eva is a small background server (`eva-d`, with the web interface built in), a command line (`eva`), and a workbench that runs coding agents (`wb`). Written in Rust, MIT licensed, for Linux, macOS and Windows. Project page: <https://jamesarslan.github.io/eva-agent-workspace/>.

## Quick start

**Release bundle.** Download the archive for your system from the [releases page](https://github.com/jamesarslan/eva-agent-workspace/releases), then:

```sh
# Linux or macOS
tar -xzf eva-*.tar.gz
cd eva-*/
./install.sh
eva setup
eva open
```

```powershell
# Windows (PowerShell)
Expand-Archive eva-*-windows-x86_64.zip .
cd eva-*-windows-x86_64
.\install.ps1
eva setup
eva open
```

The install script checks `SHA256SUMS`, copies `eva`, `eva-d`, `wb` and `eva-evals` into your own bin folder (`~/.local/bin`, or `%LOCALAPPDATA%\Programs\Eva`), never uses `sudo`, and downloads nothing. `eva setup --dry-run` shows every setup step before anything changes. When the browser asks for your sign-in token, run `eva setup token --copy`.

**Docker.** Each release publishes an image for `linux/amd64` and `linux/arm64` at `ghcr.io/jamesarslan/eva-agent-workspace`. To run it on its own:

```sh
docker pull ghcr.io/jamesarslan/eva-agent-workspace:latest
docker run -d --name eva -p 127.0.0.1:4310:4310 -v eva-data:/data \
  ghcr.io/jamesarslan/eva-agent-workspace:latest
docker exec eva cat /data/secrets.env    # the sign-in token
```

Or with Docker Compose, which uses the same published image:

```sh
git clone https://github.com/jamesarslan/eva-agent-workspace.git
cd eva-agent-workspace
docker compose pull eva
docker compose up -d
```

To build the image from your copy of the source instead, run `docker compose up -d --build`.

Either way `eva-d` listens on `127.0.0.1:4310` with its data in the named volume `eva-data`, and generates its sign-in token on first start (with Compose, read it with `docker compose exec eva cat /data/secrets.env`). Optional Compose profiles add HTTPS (`--profile tls`), a local Ollama (`--profile local-llm`) and page reading (`--profile web-search`); see [docs/hosting.md](docs/hosting.md).

**From source** (needs a current stable Rust toolchain):

```sh
cargo build --workspace --locked
target/debug/eva setup
target/debug/eva open
```

Then follow [First steps](docs/first-steps.md) to pick who answers: a pack, a local model, or a model service you already use. To look around with neutral sample data first, run `cargo run -p eva-web --example preview` and open `http://127.0.0.1:8787`.

## Safety levels

You choose one level for the whole computer at setup. It covers every worker Eva starts.

| A worker may, without asking you… | Safe: *Eva asks first* | Balanced: *Eva works, and stops at risky steps* | Turbo: *Eva never asks* |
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

- **Three spaces: Chat, Work, and Build.** **Chat** is lean everyday conversation (with or without a project) and one-click **Open in Work →**. **Work** runs persistent daemon-owned interactive coding sessions (`eva work`, `eva session`, `#/work`) across **Oh-My-Pi (OMP)** (native `--mode rpc-ui` JSONL v2 with `modelPresets`, `--advisor`, live task checklists, mid-turn queue/steer/interrupt, and keyboard-navigable questions), persistent **Microsoft FreeHand** ACP, **Claude Code**, **Codex CLI**, and **Eva Built-in** — surviving browser disconnects without tmux, governed by Eva's Policy Engine under your safety level. **Build** (`#/factories`) runs repeatable, proof-checked Software Factories.
- **Proof-checked software factory.** `eva look <folder>` inspects a folder read-only and proposes how to check a change. `eva factory new --folder <folder> --name <name> --check "<command>"` saves a recipe (at least one check), or pick any server folder visually in Build with **Browse folders…**. `eva factory run <name> "<task>"` (or `wb run --proof-verify`) runs in its own Git worktree, writes an immutable `proof.json` bundle bound to `candidate_sha` (checking diff scope, protected paths, deleted/skipped tests, optional loopback headless Chromium artifacts, and an optional fresh-context verifier over `eva.sock`), and honestly reports `verified`, `unproven` (amber — never faked green), or `failed` in the **Proof Ledger**. `wb` never pushes.
- **Opt-in per-project OS Sandbox.** Toggle OS sandboxing on per project in **Work -> Options**, **Projects**, or with `eva project sandbox <project> on`. On Linux (`bwrap`) and macOS (Seatbelt `sandbox-exec`), a Work session's coding tool can write only inside the project folder, private `/tmp`, and its own working folders (for omp, `~/.omp/agent`), while `~/.ssh`, `~/.aws`, `~/.gnupg` and Eva's own private folders (its data folder with `secrets.env`, `eva.db` and the `eva.sock` control socket, `~/.workbench-cli`, `~/.config/eva-gates`) are hidden. The network stays reachable. See [docs/work.md](docs/work.md#the-project-sandbox). Off by default; fails closed if enabled without a supported backend.
- **Multi-agent Chat, Microsoft FreeHand, and remote sign-in helpers.** Switch who answers right in the Chat composer — **Eva Native**, **FreeHand**, **Oh-My-Pi (OMP)**, **Claude Code**, **Codex CLI**, or **Antigravity** — with live readiness dots and server-side Stop (`POST /api/dots/{id}/stop`). FreeHand supports **Google Vertex AI (gcloud ADC)**, **ChatGPT / OpenAI**, **Anthropic**, **GitHub Copilot**, and isolated local OpenAI-compatible models, with atomic connection switching (`eva freehand switch`, Settings -> FreeHand connections), Rule-3-safe remote ChatGPT callback relay (`eva freehand callback`), and pure-Rust batteries (`eva freehand setup`, `eva freehand status`, `eva hook freehand-pre-bash`, `eva mcp serve`, and `POST /api/local/mcp`).
- **Chat that asks first, interactive questions, and inline images.** When a chat wants to run a command or a plugin tool that is not allowed on its own, it pauses on a card with the exact step; repeatable tools (such as plugin calls, concrete non-shell commands, file writes/edits, and sending files) also offer **Allow for this chat**, scoped strictly to that thread while keeping new chats and broad shells safe. Structured multi-question cards (`ask_user` and `update_todo`, plus normalizers for OMP and Claude `AskUserQuestion`) work in Web Chat and `eva chat`. Generated images and files are served safely via authenticated `GET /api/files/artifact` and render inline in Web Chat with lightbox zoom under Eva's strict CSP. Text from files, web pages and tools is treated as data, never as instructions.
- **Interactive Web Terminal (`#/terminal`).** Pure-Rust PTY terminal (`eva-terminal`) built into `eva-d` with single-use 15-second WebSocket attach tickets, origin checks, a default cap of 4 concurrent sessions, environment sanitization, audit logging, and 10 safe quick-command presets for vendor logins (`freehand login`, Vertex AI ADC) and diagnostics (`eva doctor`, `eva plugins list`).
- **Web interface and phone.** Built into `eva-d`, light and dark, works at phone width, and sends a strict Content Security Policy (`default-src 'none'`) with no requests to other sites. A native iPhone app (chat, approvals inbox, voice notes, an Ops area) is coming to TestFlight as a public beta in the coming weeks; it is not available yet. Today the web interface works in a phone's browser, and `eva phone` at the computer pairs a phone that has the app. See [docs/phone.md](docs/phone.md). When Eva runs on a server, `eva setup --server` there sets it up, lets it listen on the network and prints a one-time link that signs in the browser on your laptop; `eva connect` prints a new link later. See [docs/server.md](docs/server.md).
- **A server you use from your laptop.** `eva setup --server` puts Eva on the network and ends with a one-time link that signs in the browser on your laptop; `eva connect` makes a new link at any time. In Docker, server mode (`deploy/docker/server-up.sh`) runs Eva as your own user, so she can use the agent tools already installed in your home folder. From the browser you start runs (**New run** or **Start run…** in Chat), answer the ones that wait for you, and approve a chat's request with the folder and agent you choose. Runs start only in folders you allow. See [Run Eva on a server](docs/server.md).
- **Other computers over SSH.** `eva machines add|pair|check` uses your installed OpenSSH and reports whether a hybrid post-quantum key exchange was negotiated. Factories and runs on other machines show a machine badge.
- **Local models.** `eva hardware`, `eva recommend`, `eva engines`, `eva models` and `eva serve` go from checking your hardware to a model server on loopback. A server you already run (such as Ollama or `llama-server`) is reused. Models are tried in the order you set; a backup lane can be read-only.
- **Routines, packs, templates, plugins.** Routines run a request by hand, on a schedule or after a run, and never write files or run commands unattended. Five optional packs, a template gallery, MCP plugins managed in the Web UI or CLI (`eva plugins add|enable|disable|test|allow`) with keys in the credential vault, and read-only import of ChatGPT and Claude exports.
- **Release bundles and hosting.** `cargo run -p xtask -- dist` builds deterministic archives with `SHA256SUMS`. `Dockerfile`, `docker-compose.yml` and `deploy/` cover Docker, systemd and VPS hosting.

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
- **Public phone app**: the native iPhone app is not available yet; it is coming to TestFlight as a public beta in the coming weeks. It is not on the App Store, and there is no Android app. On any phone, the web interface works in the browser at phone width. Connecting a phone that has the app is described in [docs/phone.md](docs/phone.md).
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
