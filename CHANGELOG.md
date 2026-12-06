# Changelog

All notable changes to Eva are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- **Eva tells you when a run she started has finished.** When a Workbench run that Eva launched (from a chat, the message bot, a recording or the API) completes or merges, she posts one plain message in the chat it was asked from (notice kind `task_finished`) and sends the same text on the message bot: what the job was, in which folder, how long it took, whether its checks passed ("finished, not checked" when no check ran), where to look, and the run id. It is sent once per run, also across restarts; runs you start yourself with `wb`, failed runs (which already raise a card), and launches recorded before this version stay silent. Launch records now keep the chat a run was asked from. See [docs/who-does-the-work.md](docs/who-does-the-work.md#when-a-run-finishes).
- `eva endpoints` now includes port `10540` in its default local-server sweep, so a local `llama-server` started with the recommended local model command is detected without passing the URL by hand.

### Changed

- `cargo run -p xtask -- dist --check` can now be run without a `<bundle>` argument; when omitted it checks the default archive for the current platform under `target/dist/` (passing an explicit `<bundle>` path still works).
- `wb` now uses ratatui 0.30 and crossterm 0.29, and `eva` uses crossterm 0.29. This removes `lru` 0.12, which has a reported soundness problem (its `IterMut` breaks Rust's borrowing rules). The `wb` screens look the same as before.
- `THIRD-PARTY-NOTICES.txt` now names only the third-party packages that are really built into `eva`, `eva-d`, `wb` and `eva-evals`. The list now comes from `cargo tree`, and the licences still come from `cargo metadata`. Before, the list came from the dependency graph in `cargo metadata`, which also holds optional dependencies that the build leaves off, so it named some packages that are never built (on macOS, four packages that only Linux builds use).

### Fixed

- On Windows, `eva doctor` now checks `PATHEXT` executable shims (`.EXE`, `.CMD`, `.BAT`, `.COM`) before extensionless files in `PATH`, so npm-installed agent CLIs (`pi`, `codex`, `opencode`) report their real versions instead of `version unknown`.
- On Windows, `eva factory new` and factory folder normalization now strip the `\\?\` verbatim canonical path prefix before saving recipes or comparing folder keys.
- `wb` now skips untracked build-artifact directories (`target/`, `__pycache__/`, `node_modules/`, `.pytest_cache/`, `.mypy_cache/`) when staging changes in repositories without a `.gitignore`, preventing compiled binaries and bytecode caches from being committed (already-tracked files inside those directories are still staged normally, and `.gitignore` is never modified).
- **A tool call cut off by the output limit no longer ends the chat turn.** When a local model ran into its output limit in the middle of a tool call, the half-written call went back to the model server, `llama-server` answered HTTP 500 ("Failed to parse tool call arguments as JSON"), and the chat fell back to the older engine, which has no tools. Now the call goes back well-formed, the model is told it was cut off and to send a shorter call, and that next call thinks less so the whole limit is there for the call.
- `thinking_headroom_tokens` on an `"openai"` lane is now added to the output limit in chat, as it already was for `"vertex"` lanes. See [docs/models-and-lanes.md](docs/models-and-lanes.md).

## [0.11.0] - 2026-12-06

First public release, at <https://github.com/jamesarslan/eva-agent-workspace>.

### Added

- **Recommended local model:** [docs/recommended-local-model.md](docs/recommended-local-model.md) recommends Qwen4-35B-A3B-Pi-Agent (Apache-2.0, a fine-tune made by Eva's author) for agent work on a computer with a 16 GB graphics card or more: which file fits which hardware, starting `llama-server` on loopback, adding it with `eva lanes add`, and making it answer first with another lane as a backup.
- **Release text from this changelog:** a version tag publishes a GitHub Release whose text is that version's section of this file, followed by install notes and how to check downloads against `SHA256SUMS`. Started by hand, the release workflow builds and checks everything without publishing a release.
- **Container image for amd64 and arm64:** each release publishes `ghcr.io/jamesarslan/eva-agent-workspace` with the tags `<version>`, `<major>.<minor>`, `latest` and `sha-<commit>`. Each architecture is built on a runner of that architecture, and the two are joined into one multi-architecture image.
- CI also builds and checks a Linux release bundle (`cargo run -p xtask --locked -- dist`, then `dist --check`), so a change that breaks the bundle shows up before a version tag.
- **Third-party licence notices:** every release bundle now has `THIRD-PARTY-NOTICES.txt`, and the container image has it under `/usr/share/doc/eva/`. It lists each third-party package built into `eva`, `eva-d`, `wb` and `eva-evals` for that platform with its licence and the licence texts. Building a bundle stops when a package has no licence or one outside the allowed list. `cargo run -p xtask --locked -- notices` writes the file on its own.
- **Safety level (Safe, Balanced, Turbo):** one computer-wide ceiling on what Eva may do without asking, kept in `<EVA_HOME>/work-level.json` with an append-only history in `work-level-history.jsonl`. A missing or broken file counts as Safe.
- `eva level` shows the level; `eva level safe|balanced|turbo` changes it at the computer. Turbo prints what it means and needs the word `turbo` typed (or `--confirm turbo` without a terminal); `--yes` is never enough.
- `eva setup` asks for the level (three choices, Safe by default) and takes `--level` for scripts. `eva setup --yes --level turbo` is refused. The plan and `eva doctor` show the level; `eva doctor` warns on Turbo.
- `GET` / `PUT /api/local/work-level` and the `work_level` health feature. Over HTTP the level can only be kept or lowered; raising answers `403` with the command to run at the computer.
- `wb run` and `wb batch` take `--safety safe|balanced|turbo` (default `balanced`, the earlier behaviour). Safe forces hands-on, keeps read-only stages read-only for every worker, uses the narrowest worker permissions, refuses workers it cannot hold, and stops on a risky command or a built-in protected path. Balanced pauses for approval at those. Turbo has no built-in risky list.
- **Phone pairing:** connect the iPhone app in one step. `eva phone` at the computer Eva runs on (also over SSH) shows a one-time code drawn in the terminal and an `eva://pair` link, lists the addresses the phone will try (same network, VPN, internet), and waits until the phone connects. `--url` adds and remembers an address (`eva phone forget <url>` drops it), `--name`, `--no-wait`, `--no-qr`, and `eva phone status`. The web interface has the same under **Settings → Phone → Show a code**. The code is 128 random bits, works once and for 10 minutes, and five wrong codes cancel it. New routes: `POST`/`GET`/`DELETE /api/local/phone/pair`, `DELETE /api/local/phone/addresses`, and the token-free `POST /api/pair/claim`, which hands the phone the sign-in token for the right code (10 failed tries per 10 minutes per address, then `429`). Health feature `phone_pairing`. A connected phone is written to the audit trail as `phone_paired`, never with the token or the code. See [docs/phone.md](docs/phone.md).
- **Projects:** folders that chats belong to. Add them with `eva project add <folder>` on the computer Eva runs on (any folder) or with **Add project** in the web interface (folders inside the home folder, with suggestions and a folder picker). A chat in a project works in that folder with Eva's own chat engine and is told the project's name and folder; the agent's permissions and approval rules do not change, and a missing folder stops the chat with a plain note. The web chat history is grouped by project with foldable groups, a **No project** group, switched-off projects folded at the bottom, a filter for long lists, and rename and move for chats. New routes: `/api/local/projects`, `GET /api/local/folders`, `PATCH /api/dots/{id}/threads/{thread_id}`; chats carry `project_id`; health feature `projects`. See [docs/projects.md](docs/projects.md).
- **Change the model order while Eva runs:** choose which model answers first, move models up or down, and leave one out for now, without editing `eva.toml` or restarting. The file stays the base; your choice is kept across restarts and counts from the next chat message, routine and note summary. `GET` / `PUT` / `DELETE /api/models/order` (also on the local socket) and the `model_order` health feature; `/api/overview` and `/api/local/lanes` follow the new order. Each change writes an audit line `model_order_changed`. Not covered: the fixed preset order of the live lookup helper.
- `eva lanes order` shows the order Eva uses now and which model answers first; `eva lanes order <name>...`, `eva lanes use <name>`, `eva lanes skip <name>`, `eva lanes unskip <name>` and `eva lanes order --reset` change it at once. `wb order` (with `use`, `skip`, `unskip` and `--reset`) does the same. Both say so in one sentence and exit with code 2 when Eva is not running.
- **Eva's first pick:** under the default run route you can choose which agent Eva uses first, instead of only `[workbench] default_profile` in the file. `PUT /api/workbench/route` accepts `default_profile` (`null` or `""` goes back to the file), refuses an unknown agent (`422 unknown_profile`) or one that is not installed (`409 profile_missing`), and writes an audit line `workbench_first_pick_changed`. `GET` adds `default_profile_source` and `can_set_default_profile`; health feature `run_route_first_pick`. The run route is also on the local socket.
- `eva route` and `wb route` show who does the work for new runs, Eva's first pick and the agents installed; `eva route default|agy-only` and `eva route --first-pick <agent>|file` change them. A command started by Eva itself can show the route but not change it. See [Who does the work](docs/who-does-the-work.md).
- `eva doctor` lists Antigravity (`agy`) among the agent command-line tools it looks for.

### Changed

- The repository is <https://github.com/jamesarslan/eva-agent-workspace> and the project page is <https://jamesarslan.github.io/eva-agent-workspace/>. `eva update --check` looks for new releases there, and `docker-compose.yml` names the published image `ghcr.io/jamesarslan/eva-agent-workspace`.
- The iPhone app is described as it is: not available yet, coming to TestFlight as a public beta. The web interface works at phone width in the meantime.
- The workflows give each job only the permissions it needs, keep no token in their checkouts, and pin every action from outside GitHub to a full commit.
- `wb` commits and merges a run's work under the name and e-mail Git has for the repository's owner, instead of its own "Workbench CLI" name. The old name is used only when Git has no name and e-mail at all, so a run still finishes on a fresh computer.
- The level is a ceiling: factory levels above it are refused (`409 above_work_level`), stored factories above it run at it and say so (`effective_level`, `level_note`), agent capability raises and `--allow` above it are refused, and the factory engine and daemon launches pass it to `wb`.
- Codex read-only stages now run with `--sandbox read-only`, and Codex build stages with `--sandbox workspace-write`.
- The factory graph route reports `protection_enforced` from a cached check of the installed `wb`.
- The quick lookup worker asks before each tool call at Safe instead of approving all tool calls.
- `GET /api/dots/{id}/threads` takes `?limit=` (default 200, at most 1000) and says `has_more`; the web interface asks for the newest 500 chats.
- The chats table gains a `project_id` column; databases from before open unchanged.
- Slack checks no longer assume fixed channel names; set them in `eva.toml` under `[connectors]` as `slack_channels = ["general", "bugs"]`. With no list, the chat look-ups and the morning brief look at the channels with recent activity that the signed-in Slack user is a member of, and at recent direct messages. Entries that are not plain channel names are ignored. **Upgrade note:** an install that relied on the channel list built into earlier versions must now list its channels in `slack_channels`.
- The morning brief asks for every connected mail account instead of "both" accounts, and the old dashboard's quick actions no longer name channels, people or a personal and a work account ("Check my unread mail", a brief "across the tools that are connected").
- The stored first pick is used everywhere the file's `default_profile` was: runs started from chat, the agent list Eva is shown, and Telegram. The `eva lanes move`, `on` and `off` help says they take effect after a restart.

### Fixed

- A model that breaks its connection just after answering no longer makes the chat request fail. On macOS the HTTP library could stop with an internal error at that moment; the call now counts as an unreachable model, so the next model in the order answers.
- On Windows, a request that carries a body and is refused for a missing or wrong sign-in token (`401`) or too many tries (`429`) no longer resets the connection ("An established connection was aborted", error 10053). The daemon now reads the unread body (up to 1 MiB, for at most 2 seconds) before it answers, so the client gets the refusal instead of a network error. The same applies to refusals from `POST /api/pair/claim`.

### Security

- The `zip` library moves from 2.6 to 9.9. Versions before 9.0.5 have published flaws in how archives are read (two entries under one name read differently by different tools, unbounded symlink targets, an authentication check skipped on a cut-off encrypted entry). Eva reads zip files when it unpacks an engine bundle, imports chat exports and checks a release bundle. An entry whose name cannot be read is now refused (engine bundles, release checks) or skipped (chat imports).

## [0.10.0] - 2026-12-04

### Added

- **Unified pure-Rust release:** Consolidated the `eva-d` daemon, `eva` CLI, `wb` workbench CLI, and 25+ supporting library crates into a single Cargo workspace (`edition = "2021"`).
- **Local-first daemon and web interface (`eva-d`, `eva-web`):** Loopback-by-default HTTP server and Unix socket support, single-owner bearer token authentication with per-client brute-force rate limiting (`429 Too Many Requests` + `Retry-After`), optional Cloudflare Zero Trust Access allowlist, live SSE turn streaming, inline approval cards, routines, notes, and run watching.
- **Adaptive Rust harness & model routing (`eva-harness`, `eva-router`, `eva-recommend`, `eva-endpoints`):** Multi-tier failover router across local OpenAI-compatible servers and cloud providers, hardware inspection (`eva doctor`, `eva hardware`, `eva engines`), model recommendations, built-in page reading, and MCP plugin support.
- **First-time setup, packs, and verifiable bundles (`eva-setup`, `eva-packs`, `xtask`):** Non-destructive `eva setup`, on-demand use-case packs, session import (`eva import`, `eva history`), SSH machine management (`eva machines`), and reproducible release archives with `SHA256SUMS`.
- **Workbench CLI (`wb`):** Isolated Git worktree task runner, memory guard, doctor checks, and deterministic secret scanner (`wb scan .`).
- **Open-source release governance:** Added MIT `LICENSE`, `SECURITY.md`, `CONTRIBUTING.md`, `CODE_OF_CONDUCT.md`, GitHub issue/PR templates, Dependabot configuration, and workspace Cargo package metadata.
