<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="../brand/eva-mark-light.svg">
    <source media="(prefers-color-scheme: light)" srcset="../brand/eva-mark.svg">
    <img alt="Eva" src="../brand/eva-mark.svg" width="48">
  </picture>
</p>

# Eva documentation

This index lists every documentation page in `docs/`. For an overview of the repository, see the [front page](../README.md).

## Start here

- [First steps](first-steps.md) — from the unpacked bundle to your first answer, plus installing beside another Eva.
- [Getting started](getting-started.md) — install from a release bundle or build from source, run setup, open the web interface, pick a pack, and start a chat.
- [Setup and service](setup-and-service.md) — what `eva setup` does, `eva service`, installing next to an existing Eva, and removing Eva.
- [Packs](packs.md) — the five use-case packs, reusing a local model server, download sizes, stopping and resuming, and what "partly set up" means.
- [Commands](commands.md) — every `eva` subcommand with options and examples.
- [Hosting](hosting.md) — native packages, Docker & Compose, VPS (Caddy / Cloudflare Tunnel), Cloud PaaS (Fly.io, Railway, Render), backups, upgrades, and security checklist.
- [Maintenance and operations](maintenance.md) — safe update checks (`eva update`), upgrades and instant rollback, `EVA_HOME` backup/migration, token rotation, and troubleshooting.

## Using Eva

- [Agent workspaces](agent-workspaces.md) covers first-run permissions, specialists, private browsers, remote sessions, team plans, skill imports and memory.
- [Today](today.md) brings requests, live work, local runs, checks and routines together in one view. Use `eva today` in a terminal.
- [Worked recipes](recipes.md) cover a bug report, meeting notes and a release decision. [Template gallery](templates.md) explains how to customize them.

- [Web interface](web.md) — every view (including multi-agent Chat, Freeform mode, inline images, and Web Terminal), with desktop and phone-width screenshots.
- [Run Eva on a server, control it from your laptop](server.md) — `eva setup --server` in one command, `eva connect` and a one-time link for the browser on another computer, pasting the code when the link does not open, Eva in Docker, and what the link is and is not.
- [Connect the iPhone app](phone.md) covers pairing a separately distributed app with `eva phone`, network choices and troubleshooting. The [mobile web interface](web.md) ships in this release.
- [Checking Eva on Windows](windows-validation.md) — what CI proves there, what to check by hand, and one known gap.
- [Projects](projects.md) — folders that chats belong to: adding them, which folders are allowed, what a chat in a project does, switching off and removing.
- [Work sessions](work.md) — a coding tool working live in a project: Work versus Chat and Build, starting a session, presets, trust modes and the safety level, approvals and questions, send, queue, steer and interrupt, what happens when Eva restarts, the project sandbox, and limits.
- [Routines](routines.md) — scheduled read-only tasks, draft sentence forms, unattended safety rules, outcomes, settings, and limits.
- [Web reading](web-reading.md) — how Eva reads web pages, why private addresses are refused, and how to connect a page-reading service.
- [Plugins](plugins.md) — the plugin catalogue, adding and testing accounts in CLI or Web UI, enabling per harness, allowing tools, and using plugins in chat.
- [Local models](local-models.md) — step-by-step path from checking hardware to running a local model server.
- [Recommended local model](recommended-local-model.md) — the fine-tune we recommend for agent work on a computer with a 16 GB graphics card or more: which file fits, starting it with `llama-server`, and making it Eva's first model with a backup.
- [Models and lanes](models-and-lanes.md) — `chat_engine` (`harness`, `freehand`, connected CLI agents, and `classic`), Microsoft FreeHand setup and providers (including Vertex AI ADC and local models), how `eva-router` and `eva-turns` choose model lanes, changing the order while Eva runs, read-only backup lanes, and fitting small models.
- [Who does the work](who-does-the-work.md) — the run route (Eva chooses, or Antigravity only with your Gemini subscription), Eva's first pick, and where to change them.
- [Machines](machines.md) — attaching, pairing, and checking remote computers over SSH.
- [Bringing chats along](bringing-chats-along.md) — importing ChatGPT and Claude exports and reading earlier sessions from other tools.

## Safety, security, and internals

- [Safety](safety.md) — what Eva does on its own, how chat asks first, session-scoped "Allow for this chat" approvals, and what `eva doctor` checks.
- [Measuring the harness](measuring.md) — running `eva-evals` against a local model server, reading reports, and comparing runs.
- [Privacy and security](privacy-and-security.md) — where data lives, what leaves the computer, and how tokens and the vault work.
- [Architecture](architecture.md) — crate map and how a chat turn flows.
- [Release bundles](release-bundles.md) — building and checking deterministic archives with `xtask`.
- [Brand and logo](brand.md) — logo files, colours, and usage rules.

## For app and contributor work

- [Newer daemon API routes](api-newer.md) — routes and feature flags for the safety level, code factories, projects, phone pairing, the model order, the run route, FreeHand and harness settings, interactive questions, safe artifacts, Web Terminal, the Eva MCP server, plugin CRUD, and session-scoped tool approvals.
- [Chat stream contract](stream-contract.md) — the events and fields of the streamed chat route that clients may rely on; a test checks the daemon against this page.
- [Feature parity](parity.md) — the abilities carried over from the programs Eva replaced, each with the tests that prove it; a test checks this page against the workspace.
