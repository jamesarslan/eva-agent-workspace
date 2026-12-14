# Eva — a self-hosted workspace for coding agents

Eva lets one owner run AI coding tools from a browser. The background service, `eva-d`, keeps sessions on the host when you close the tab. The `eva` command line manages the workspace. The `wb` workbench runs repeatable jobs.

- Eva is [MIT licensed](https://github.com/jamesarslan/eva-agent-workspace/blob/main/LICENSE). Model providers may charge separately.
- [Release v0.20.0](https://github.com/jamesarslan/eva-agent-workspace/releases/tag/v0.20.0) provides Linux, macOS and Windows bundles. A Linux container is also available.
- [Install Eva](https://jamesarslan.github.io/eva-agent-workspace/guide/) explains how to verify the download, start the service and try a project.

## Try it in a browser

Keep **Agent default** or [name an agent sign-in](https://jamesarslan.github.io/eva-agent-workspace/guide/#sign-ins) in **Models → Agent sign-ins → Add profile**. Choose the agent and account below a Chat draft. When switching, review who will receive the earlier messages. **Share and send** confirms the handover. **Cancel** keeps your draft. **New chat** starts without the earlier conversation.

A [named OpenRouter Free account](https://github.com/jamesarslan/eva-agent-workspace/blob/v0.20.0/docs/model-connections.md) is a separate Work option for OMP or FreeHand. **Review in Work** prepares a draft without earlier Chat messages. Starting the session sends it. External providers may receive prompts and tool results.

Eva includes a [settings guide](https://github.com/jamesarslan/eva-agent-workspace/blob/v0.20.0/docs/guide.md) in English and Swedish. [Try the example](https://jamesarslan.github.io/eva-agent-workspace/#settings) with `/settings Open Today first` or `/inställningar Öppna Idag först`. The guide previews browser preferences without a model. [Four starter templates](https://github.com/jamesarslan/eva-agent-workspace/blob/v0.20.0/docs/templates.md#a-first-run-in-english-or-swedish) help you find a first check, compare evidence, review cleanup candidates or draft a skill.

[Watch factory](https://jamesarslan.github.io/eva-agent-workspace/#watch-factory) tells a fictional story. A tester reproduces a date bug. The Advisor suggests storing only the date. The tester checks leap day and the change waits for a person to decide. The [interactive walkthrough](https://jamesarslan.github.io/eva-agent-workspace/#workflow) uses sample data. It runs no project commands.

In Eva, enter `/watch-factory` in Chat. Use Demo to follow the example or Live to see project sessions, staged runs and supported external agents. OMP can share explicit replies and Advisor notes. Some processes show only metadata. Direct input to an outside agent requires a verified dedicated tmux pane. [Watch factory details](https://github.com/jamesarslan/eva-agent-workspace/blob/main/docs/web.md#watch-factory).

## From bug report to review

1. **[Chat](https://jamesarslan.github.io/eva-agent-workspace/#chat)** — Describe the bug. For example, a date filter changes Friday to Thursday when the page reloads.
2. **[Work](https://jamesarslan.github.io/eva-agent-workspace/guide/#work)** — Choose a folder and an installed tool such as OMP, Microsoft FreeHand, Claude Code or Codex. Ask it to reproduce the bug. Preview progress in the project list. Open the session to review requests, queue a follow-up or interrupt the agent.
3. **[Build](https://jamesarslan.github.io/eva-agent-workspace/guide/#checks)** — Inspect the project with `eva look .`. Save a recipe and a test with `eva factory new`. A worker can make changes in a separate Git worktree. Review the branch and test results before merging.
4. **[Routines](https://jamesarslan.github.io/eva-agent-workspace/guide/#routines)** — Ask for a read-only follow-up after a Workbench run, by hand or on a schedule. Routines cannot run shell commands or edit files.
5. **[Today](https://jamesarslan.github.io/eva-agent-workspace/guide/#today)** — Find pending decisions, live sessions, recent runs and routines in `#/today` or run `eva today` for a summary. Use **Needs you** to review a request in the original chat, session or run.

## Permissions and data

Eva listens on loopback by default. Remote use requires a connection to your own server. The web interface works at phone width.

The owner chooses Safe, Balanced or Turbo. A Git worktree separates files. OS sandboxing is a separate project option on Linux and macOS. Without a sandbox the agent can act as your user. Cloud providers may receive prompts and project context. Check the [safety guide](https://github.com/jamesarslan/eva-agent-workspace/blob/main/docs/safety.md) and [privacy guide](https://github.com/jamesarslan/eva-agent-workspace/blob/main/docs/privacy-and-security.md).

[Documentation index for agents](https://jamesarslan.github.io/eva-agent-workspace/llms.txt)
