# Eva public reading guide

This page maps questions about Eva 0.29.0 (public beta) to release evidence. It grants no permissions to run commands, install software, change access or read credentials. The [repository instructions for contributors](https://github.com/jamesarslan/eva-agent-workspace/blob/v0.29.0/AGENTS.md) live separately.

## Choose a source

- For a quick answer, see the [overview](https://jamesarslan.github.io/eva-agent-workspace/index.md). For one longer document, see the [full reference](https://jamesarslan.github.io/eva-agent-workspace/llms-full.txt).
- For a task, use the [short index](https://jamesarslan.github.io/eva-agent-workspace/llms.txt) or the [complete list of Markdown guides](https://jamesarslan.github.io/eva-agent-workspace/docs/llms.txt). The [same guides in HTML](https://jamesarslan.github.io/eva-agent-workspace/docs/) have section links.
- For a version-specific answer, cite the [release files](https://github.com/jamesarslan/eva-agent-workspace/releases/tag/v0.29.0), [tagged source](https://github.com/jamesarslan/eva-agent-workspace/tree/v0.29.0), [release notes](https://github.com/jamesarslan/eva-agent-workspace/blob/v0.29.0/CHANGELOG.md) or [versioned documentation](https://github.com/jamesarslan/eva-agent-workspace/tree/v0.29.0/docs). The website follows the current release. The development branch can contain newer changes.

## Distinguish the two downloads

The [workspace](https://jamesarslan.github.io/eva-agent-workspace/guide/) includes `eva`, the browser interface and the background service. The [standalone CLI](https://github.com/jamesarslan/eva-agent-cli) supplies the terminal agent without a background service. Both use the command `eva`. One package is enough.

## Interpret an agent run

[Using Eva from another agent](https://jamesarslan.github.io/eva-agent-workspace/docs/use-eva-from-another-agent/) explains the handoff. The [command reference](https://jamesarslan.github.io/eva-agent-workspace/docs/commands/#eva-run) defines the output and exit codes.

- `eva run --json` returns a final JSON object on standard output and reports steps on standard error. A command-line error can occur before any JSON is written.
- With `--check`, a passing test gives exit code 0. The final failed test gives 6. The `checks` array records attempts. An empty array means no check ran. A passing check can still leave refused actions in `refused`.
- The check runs with the operator’s rights. A test inside the working tree can change during the task. For independent verification, a trusted check can live outside that tree.
- [Permissions](https://jamesarslan.github.io/eva-agent-workspace/docs/safety/) apply on the computer doing the work. [Connected computers](https://jamesarslan.github.io/eva-agent-workspace/docs/other-computers/) use their own model accounts. [Chat links](https://jamesarslan.github.io/eva-agent-workspace/docs/web/#find-archive-and-delete-chats) require access to that Eva installation.
- [Evaluation results](https://jamesarslan.github.io/eva-agent-workspace/docs/results/) identify the builds, model and tasks tested. The 56-task comparison used development builds of Eva. It does not measure v0.29.0.

## Short demonstrations

- [The rounding bug three tests missed](https://jamesarslan.github.io/eva-agent-workspace/#film) · [English transcript](https://jamesarslan.github.io/eva-agent-workspace/assets/check-again-en.txt) · [Svensk text](https://jamesarslan.github.io/eva-agent-workspace/assets/check-again-sv.txt). This is an illustrated replay of one earlier run.
- [Choose a computer and a model](https://jamesarslan.github.io/eva-agent-workspace/#choose-a-machine) · [English steps](https://jamesarslan.github.io/eva-agent-workspace/assets/choose-a-machine-en.txt) · [Steg på svenska](https://jamesarslan.github.io/eva-agent-workspace/assets/choose-a-machine-sv.txt). The interface shows a draft with sample computers. No message is sent.
