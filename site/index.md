# Eva — a self-hosted workspace for coding agents

Eva lets one owner run AI coding tools from a browser. The background service, `eva-d`, keeps sessions on the host when you close the tab. The `eva` command line manages the workspace. The `wb` workbench runs repeatable jobs.

- License is [MIT](https://github.com/jamesarslan/eva-agent-workspace/blob/main/LICENSE). Model providers may charge separately.
- [Release v0.16.0](https://github.com/jamesarslan/eva-agent-workspace/releases/tag/v0.16.0) provides Linux, macOS and Windows bundles. A Linux container is also available.
- [Install Eva](https://jamesarslan.github.io/eva-agent-workspace/guide/) explains how to verify the download, start the service and try a project.

## One task in three spaces

1. **Chat** — Describe the bug. For example, a date filter changes Friday to Thursday when the page reloads.
2. **Work** — Choose the project folder and an installed coding tool. Ask it to reproduce the bug. Inspect the result, add a follow-up or interrupt the agent. Available tools include OMP, Microsoft FreeHand, Claude Code and Codex.
3. **Build** — Save project checks for another run. A worker can make changes in a separate Git worktree. Review the branch and test results before merging.

## What Watch factory shows

[The interactive demo](https://jamesarslan.github.io/eva-agent-workspace/#watch-factory) uses fictional participants. The tester reproduces the missing day. The Advisor suggests storing only the date. The tester checks leap day and the change waits for a person to decide. These results belong to the demonstration.

[Watch factory on main](https://github.com/jamesarslan/eva-agent-workspace/blob/main/docs/web.md#watch-factory) arrived after v0.16.0. In a source build, enter `/watch-factory` in Chat to see project sessions, staged runs and supported external agents. OMP can share explicit replies and Advisor notes. Some processes show only metadata. Direct input requires a verified dedicated tmux pane.

## Permissions and data

Eva listens on loopback by default. Remote use requires a connection to your own server. The native iPhone app is in private testing. The web interface works at phone width.

The owner chooses Safe, Balanced or Turbo. A Git worktree separates files. OS sandboxing is a separate project option on Linux and macOS. Without a sandbox the agent can act as your user. Cloud providers may receive prompts and project context. Check the [safety guide](https://github.com/jamesarslan/eva-agent-workspace/blob/main/docs/safety.md) and [privacy guide](https://github.com/jamesarslan/eva-agent-workspace/blob/main/docs/privacy-and-security.md).

[Documentation index for agents](https://jamesarslan.github.io/eva-agent-workspace/llms.txt)
