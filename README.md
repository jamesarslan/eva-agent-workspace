# Eva

[![Latest release](https://img.shields.io/github/v/release/jamesarslan/eva-agent-workspace?sort=semver&label=release)](https://github.com/jamesarslan/eva-agent-workspace/releases/latest)

**Give Eva a bug and a test.** Eva is an open-source coding agent for your terminal, desktop and browser. With `eva run --check`, your test decides whether the fix worked.

**[Public beta 0.32.0](CHANGELOG.md)** · [Install Eva](docs/getting-started.md) · [Try a starter agent](docs/first-steps.md#6-pick-who-answers) · [Choose optional tools](docs/batteries.md)

**New in 0.32.0: [choose access for one session](docs/work.md#starting-a-session).** Start in Chat, then open Work to review the project, model and permissions. Try a change without saving it as the project default. You can turn off **Allow everything** at any time, and it never carries over to the next session.

[Review what a bot learns while idle](docs/web.md#project-assistants-and-dream-mode) · [Make a chart or PDF](docs/batteries.md#make-a-chart-picture-or-pdf) · [Link a dedicated WhatsApp number](docs/messaging.md#use-a-linked-whatsapp-device)

**Using MCP servers?** [Connect an app](docs/plugins.md#native-tool-calls) and ask Eva to look something up. In Work, open a tool step to inspect the saved input and output.

[Watch the one-cent fix · 36 seconds](https://jamesarslan.github.io/eva-agent-workspace/#film) · [Choose a computer and model · 32 seconds](https://jamesarslan.github.io/eva-agent-workspace/#choose-a-machine) · [Docs for agents](https://jamesarslan.github.io/eva-agent-workspace/llms.txt)

In the example below, all three project tests passed. A separate check caught a half-cent rounding error. Eva tried again and the same check passed. You can review the file edits and use `/undo` to take them back.

<p align="center"><img src="docs/images/check-decides.png" width="520" alt="A terminal. Eva changes price.js. The model reports that npm test passed and writes: Not verified: nothing. Then Eva runs the check, and it fails with exit code 1. Eva changes price.js again, and the check passes on the second of three runs."></p>

*A real run in a sample project, with a 30B model on one graphics card and an adapter by Eva’s author. The model wrote that nothing was left to verify. The check, a test kept outside the project, found a mistake in the rounding, so Eva went on. That rule stood only in the test, not in the task. Ten runs of this job all ended with a passing check. “…” marks what was left out.*

**Only need the terminal?** The [standalone installer](https://github.com/jamesarslan/eva-agent-cli#what-the-install-script-does) checks the download and installs one program in your account. Review the script before running it.

macOS or Linux

```sh
curl -fsSL https://raw.githubusercontent.com/jamesarslan/eva-agent-cli/main/install.sh | sh
```

Windows PowerShell

```powershell
irm https://raw.githubusercontent.com/jamesarslan/eva-agent-cli/main/install.ps1 | iex
```

**Get Eva:** [Windows · Mac · Linux](https://github.com/jamesarslan/eva-agent-workspace/releases/latest) ([step by step](docs/getting-started.md)). On a Mac, first [switch on `eva` for the terminal](docs/getting-started.md#on-a-mac-the-eva-app). Then, in your project:

```sh
eva run --check "npm test" "Fix the bug that makes the test fail. Leave the test unchanged."
```

**Let your agent set it up.** Paste this into Claude Code, Codex or another coding agent:

```text
Set up Eva on this computer. Read https://raw.githubusercontent.com/jamesarslan/eva-agent-workspace/main/docs/use-eva-from-another-agent.md and follow the text under “Let your agent set it up”.
```

It asks which Eva you want, looks for a model and tries one small task. You type keys and sign in yourself, never in its chat. [How another agent works with Eva](docs/use-eva-from-another-agent.md)

Free, also for paid work, and without an Eva account. She works with your permissions and has no sandbox, and the programs are not signed yet, so Windows and macOS warn you. [Read this before you run her](#before-you-run-her).

## What you get

### Your test has the last word

When the model says it is finished, Eva runs your command. If it fails, the model reads the output and goes on. After three failed checks she stops, says that it still fails and ends with exit code 6, so a script knows it too. You can set another number. [How the check works](docs/commands.md#eva-run)

No test at hand? Type `eva` in a folder and tell her what you need.

### Decide what Eva can change

For a review, choose **Eva Native → Project tools → Read only**. Eva can inspect the project but cannot edit files or run commands. For a fix, start another session with the access it needs. In the terminal, replace `demo-repo` with a registered project:

```sh
eva work start demo-repo --harness eva --project-tools --trust read-only --once "Explain where the discount is rounded."
```

In the browser, **Save as project defaults** is off unless you select it. In an attached terminal, `/mode status` shows the current access. [Work permissions](docs/work.md#access-and-trust-modes) · [How different agents handle requests](docs/agent-permissions.md)

### One line takes it back

<p align="center"><img src="docs/images/undo.png" width="560" alt="A terminal. After eva -c, someone types /undo. Eva lists price.js with one line added and one removed, says that commands are not undone, and asks: Take Eva’s changes to 1 file back? After yes: 1 file is as before Eva’s changes. /redo turns that around."></p>

`eva -c` opens the job again, and `/undo` puts your files back as they were before it, however many rounds it took. It works without Git, and also for files of the project that a command deleted. You see the list first. [What it covers](docs/commands.md#commands-and-keys-of-a-conversation)

### Level with Goose, on one graphics card at home

56 public tasks that nobody working on Eva had read, two tries each, the same 30B model for all on one RTX 5090:

| Program | Solved |
| --- | --- |
| Eva, build of 23 December 2026 | 95 of 112 |
| Goose 1.64.0 | 93 of 112 |
| Eva, a newer trial build | 90 of 112 |

The gaps are small enough to be chance. The model had an adapter by Eva’s author, and 0.32.0 itself has not run these tasks yet. [Every task, and how it was measured](docs/results.md)

### Your model, your key or your plan

Type [`/login`](docs/agent-sign-ins.md) in a chat, run `eva login` in a shell or open **Models** on the web page. Use `/logout` or `eva logout` to sign out or remove a key.

| You have | In Eva |
| --- | --- |
| A model server: llama.cpp, vLLM, LM Studio, Ollama | She finds it on this computer by herself. [Set one up](docs/local-models.md) |
| An API key | [Add it](docs/commands.md#eva-lanes). The service charges you |
| A ChatGPT plan | Choose [Sign in with ChatGPT](docs/agent-sign-ins.md#sign-in-with-chatgpt-in-eva-herself) in Eva or use Codex and its own sign-in |
| A Claude plan | Claude Code does the work. Eva [starts it in your project](docs/work.md) and shows its steps |
| None of these | Eva can [download a model](docs/local-models.md#download-your-first-model), from 2.7 GB. How well a small one repairs bugs was not measured |

With a model of your own, your words and files go to no model service. Web search still sends its search words out; `--no-web` turns it off. `eva run` takes the model that you chose last in this folder, and says which one it is.

### All your computers in one place, and on your phone

<p align="center"><img src="docs/images/computers-side-bar.png" width="600" alt="Eva’s page in the browser. The side bar has a group for this computer and one for gpu-box. A chat of gpu-box is open."> <img src="docs/images/phone-answer.png" width="190" alt="Eva’s page at the size of a phone. She wants to run git push in demo-shop and says: Pushing to a remote repository needs your approval. Below are the buttons Allow once, Allow everything for this session and Deny."></p>

With Eva and SSH, start, follow and stop work on [Windows](docs/other-computers.md#windows), macOS or Linux. Pick an account and model configured on the computer doing the work. Its sign-ins stay there. [Connect your computers](docs/machines.md)

The same page opens in the browser of your phone, once you [connect it](docs/server.md#step-by-step): read along, answer her question, stop her.

### Light, in Rust

| On the same Linux computer | Eva in the terminal | Goose 1.64.0 |
| --- | --- | --- |
| Program file | 31 MB | 160 MB |
| Memory while it waits for your words | 23 MB | 57 MB |

Her input line stands within 10 milliseconds. The page for your browser comes from a second program of 56 MB, which takes up to 34 MB of memory at rest. A model on your computer or a browser needs its own on top. [How this was measured](docs/results.md#how-light-is-eva)

### Only the agent, in your terminal

You want the agent and nothing around it? [eva-agent-cli](https://github.com/jamesarslan/eva-agent-cli) has it alone: one program, no service in the background, no page. The check, `/undo` and your own models are all in there.

## Before you run her

- **Sign-ins stay separate.** Each [coding agent](docs/more-coding-agents.md) keeps its own sign-in. Eva keeps her own ChatGPT sign-in in a private file on this computer and sends it only to OpenAI.
- **She works as you, without a sandbox.** In a project she edits files and runs tests without asking, and asks before steps that look risky (without a measured judge, a new install asks before other commands too). Her rules miss things: on 25 December 2026 with the current rules, 60 of 254 known dangerous steps and 7 of 40 unseen ones ran without a question by the rules alone. `eva level safe` makes her ask before every change and command.
- **Her agents may not change her.** She refuses when a program that they started wants to change her settings or answer her questions. There are [known ways around it](docs/safety.md#only-a-person-changes-eva).
- **Your test decides only what it tests.** The model can change tests inside the project, so keep an important one outside. Eva runs it with your permissions and without a question, also when it runs files that the model wrote. Without `--check`, “done” is the model’s word.
- **`/undo` is for files,** up to 5 MB each and with [other limits](docs/commands.md#commands-and-keys-of-a-conversation), not for what a command did elsewhere.
- **What leaves the computer:** a hosted model gets your words and the files she reads. Web search is on and uses DuckDuckGo, Parallel, Keenable or Exa: [use your own, or turn it off](docs/web-reading.md#web-search). With an OpenRouter account or Google Vertex AI via the Google Cloud sign-in (not an API key of Google), a small second model there sees your words and a command before some steps, unless your own model does the work. [Everything else](docs/privacy-and-security.md)
- **The programs are not signed yet:** [what to press](docs/getting-started.md#1-install-eva) on Windows and macOS.
- She never updates herself, and Esc stops her. [How to remove her](docs/maintenance.md#windows-installer-and-linux-packages).

All of it, with the numbers: [Safety](docs/safety.md).

## Licence

Eva is open source under the [MIT license](LICENSE). You can use, change, share and sell copies. Keep the copyright and permission notice with copies or substantial portions of the software.

## Read on

Open [Agents](docs/first-steps.md#6-pick-who-answers) and choose **Try in Chat** for an example you can edit. See [which tools you need](docs/batteries.md), [choose a model on another computer](docs/other-computers.md#choose-a-model-on-another-computer) or [connect Telegram or WhatsApp](docs/messaging.md). To return to the same conversation, [copy its link or ID](docs/web.md#find-archive-and-delete-chats).

- **Start:** [Getting started](docs/getting-started.md) · [A small bug to repair](docs/first-steps.md#a-small-bug-to-repair) · [Sample projects and films](https://jamesarslan.github.io/eva-agent-workspace/demos/)
- **Use:** [All pages](docs/README.md) · [Commands](docs/commands.md) · [The page in your browser](docs/web.md) · [Local models](docs/local-models.md)
- **Several computers:** [Connect them](docs/machines.md) · [Work there](docs/other-computers.md) · [Eva on a server](docs/server.md)
- **Trust:** [Safety](docs/safety.md) · [Privacy](docs/privacy-and-security.md) · [Report a weakness](SECURITY.md)
- **Changes:** [What is new](CHANGELOG.md) · [Updates and backups](docs/maintenance.md)

Eva is made by James Arslan. Something went wrong? [Open an issue](https://github.com/jamesarslan/eva-agent-workspace/issues).

### Repository layout

One Rust workspace, one job for each crate: [all crates](docs/architecture.md#all-crates-and-folders) and [how changes are checked](docs/architecture.md#how-changes-are-checked). To take part: [CONTRIBUTING.md](CONTRIBUTING.md), [AGENTS.md](AGENTS.md), [Code of conduct](CODE_OF_CONDUCT.md).
