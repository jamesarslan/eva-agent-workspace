# Eva — a self-hosted workspace for coding agents

- [Watch two real sessions](https://jamesarslan.github.io/eva-agent-workspace/demos/) and try the same checks with fictional data, three agent templates and an answer key. Choose from [16 other examples](https://jamesarslan.github.io/eva-agent-workspace/demos/#examples) for code, research, browsers and recurring work.
- [Try the agent browser](https://jamesarslan.github.io/eva-agent-workspace/demos/browser/). Check a sample packing list, take over and put one order on hold. The practice list resets on reload.

Eva lets one owner run AI coding tools from a browser. The background service, `eva-d`, keeps sessions on the host when you close the tab (with a native single-icon `eva-tray.exe` system-tray launcher on Windows). The `eva` command line manages the workspace. The `wb` workbench runs repeatable jobs.

- Eva is [MITNC-1.0 licensed](https://github.com/jamesarslan/eva-agent-workspace/blob/main/LICENSE). Model providers may charge separately.
- [Release v0.24.1](https://github.com/jamesarslan/eva-agent-workspace/releases/tag/v0.24.1) provides Linux, macOS and Windows bundles. A Linux container is also available.
- [Install Eva](https://jamesarslan.github.io/eva-agent-workspace/guide/) explains how to verify the download, start the service and try a project.

## Set up an agent

[Create a specialist](https://github.com/jamesarslan/eva-agent-workspace/blob/v0.24.1/docs/agent-workspaces.md) with its own instructions, project, model and optional browser. Pick built-in skills or review public Markdown in **Market**. Keep memory short and choose what to include in a template export.

Type `/team` in Chat to plan up to four Work sessions. Choose each folder and model before launching. Use `/remote` to check a registered SSH computer. [Connect the planner to other assistants](https://github.com/jamesarslan/eva-agent-workspace/blob/v0.24.1/docs/agent-workspaces.md#connect-hermes-openclaw-or-omp) to bring a proposal back for review.

## Pick a model for a folder

[Search saved models and presets](https://github.com/jamesarslan/eva-agent-workspace/blob/v0.24.1/docs/model-connections.md), use a subscription through its agent, or [connect a local server](https://github.com/jamesarslan/eva-agent-workspace/blob/v0.24.1/docs/local-models.md) by port. Switch the primary model in an idle OMP Work session without reopening the folder.

Choose tools for each project. To move your setup, preview the exported file on the destination computer and reconnect missing accounts there.

## Try it in a browser

After unpacking a verified release, [try Eva without installing a service](https://github.com/jamesarslan/eva-agent-workspace/blob/v0.24.1/docs/setup-and-service.md#try-eva-without-installing-it). In **First steps**, choose **Run offline checks** to test file edits and folder memory without a model account.

Keep **Agent default** or [sign in separately](https://github.com/jamesarslan/eva-agent-workspace/blob/v0.24.1/docs/agent-sign-ins.md) for each agent. For one API model across compatible agents, add a [model connection](https://github.com/jamesarslan/eva-agent-workspace/blob/v0.24.1/docs/model-connections.md) in **Models**. API usage is billed separately. When switching accounts in Chat, review who will receive earlier messages before choosing **Share and send**.

Eva includes a [settings guide](https://github.com/jamesarslan/eva-agent-workspace/blob/v0.24.1/docs/guide.md) in English and Swedish. [Try the example](https://jamesarslan.github.io/eva-agent-workspace/#settings) with `/settings Open Today first` or `/inställningar Öppna Idag först`. The guide previews browser preferences without a model. [Four starter templates](https://github.com/jamesarslan/eva-agent-workspace/blob/v0.24.1/docs/templates.md#a-first-run-in-english-or-swedish) help you find a first check, compare evidence, review cleanup candidates or draft a skill.

[Explore the interface](https://jamesarslan.github.io/eva-agent-workspace/#inside-eva) with sample project, account, plugin and session screens. [Watch the fix](https://jamesarslan.github.io/eva-agent-workspace/#watch-factory) or [reproduce it locally](https://github.com/jamesarslan/eva-agent-workspace/blob/v0.24.1/README.md#try-a-one-file-fix). A tester reproduces a date bug. The Advisor suggests storing only the date. The tester checks leap day and the change waits for a person to decide. The [interactive walkthrough](https://jamesarslan.github.io/eva-agent-workspace/#workflow) uses sample data. It runs no project commands.

In Eva, enter `/watch-factory` in Chat. Choose Play example for a rehearsal, Sessions to follow agents in a project, or Automation to see a staged run or a factory plan. OMP can share explicit replies and Advisor notes. Some processes show only metadata. Direct input to an outside agent requires a verified dedicated tmux pane. [Watch factory details](https://github.com/jamesarslan/eva-agent-workspace/blob/v0.24.1/docs/web.md#watch-factory).

## From bug report to review

1. **[Chat](https://jamesarslan.github.io/eva-agent-workspace/#chat)** — Describe the bug. For example, a date filter changes Friday to Thursday when the page reloads.
2. **[Work](https://jamesarslan.github.io/eva-agent-workspace/guide/#work)** — Choose a folder and an installed tool such as OMP, Microsoft FreeHand, Claude Code or Codex. Ask it to reproduce the bug. Preview progress in the project list. Open the session to review requests, queue a follow-up or interrupt the agent.
3. **[Build](https://jamesarslan.github.io/eva-agent-workspace/guide/#checks)** — Inspect the project with `eva look .`. Save a recipe and a test with `eva factory new`. A worker can make changes in a separate Git worktree. Review the branch and test results before merging.
4. **[Routines](https://jamesarslan.github.io/eva-agent-workspace/guide/#routines)** — Ask for a read-only follow-up after a Workbench run, by hand or on a schedule. Routines cannot run shell commands or edit files.
5. **[Today](https://jamesarslan.github.io/eva-agent-workspace/guide/#today)** — Find pending decisions, live sessions, recent runs and routines in `#/today` or run `eva today` for a summary. Use **Needs you** to review a request in the original chat, session or run.

## Permissions and data

Eva listens on loopback by default. Connect your phone browser to review a session. Optional [Telegram and WhatsApp Business chats](https://github.com/jamesarslan/eva-agent-workspace/blob/v0.24.1/docs/messaging.md) can show progress counts for selected projects but cannot approve actions.

Enable [folder memory](https://github.com/jamesarslan/eva-agent-workspace/blob/v0.24.1/docs/memory.md) for decisions that should follow a project. Notes stay on the project computer and can enter that project’s model context. Keep credentials out of prompts. Automatic masking can miss a secret.

The owner chooses Safe, Balanced or Turbo. A Git worktree separates files. OS sandboxing is a separate project option on Linux and macOS. Without a sandbox the agent can act as your user. Cloud providers may receive prompts and project context. Check the [safety guide](https://github.com/jamesarslan/eva-agent-workspace/blob/v0.24.1/docs/safety.md) and [privacy guide](https://github.com/jamesarslan/eva-agent-workspace/blob/v0.24.1/docs/privacy-and-security.md).

[Documentation index for agents](https://jamesarslan.github.io/eva-agent-workspace/llms.txt)
