# Eva

Say what is wrong. Eva works on it until your own test passes, or tells you that it still fails.

**Public beta:** Eva works every day for her author, and things still change. Keep your work in Git and tell us what breaks.

A model can say “done” while the bug is still there. Eva runs your test before she believes it, and goes back to work when it fails. `/undo` puts your files back. She runs on Windows, Mac and Linux, with a model on your own graphics card, an API key or a ChatGPT plan.

```sh
eva run --check "npm test" "Fix the bug that makes the test fail. Leave the test unchanged."
```

- [Install Eva and repair a first bug](https://jamesarslan.github.io/eva-agent-workspace/guide/) on Windows, a Mac or Linux. [Release v0.28.0](https://github.com/jamesarslan/eva-agent-workspace/releases/tag/v0.28.0) has every file. On a Mac, first [switch on `eva` for the terminal](https://jamesarslan.github.io/eva-agent-workspace/guide/#mac-terminal).
- Let your agent set it up: paste “Set up Eva on this computer. Read <https://raw.githubusercontent.com/jamesarslan/eva-agent-workspace/main/docs/use-eva-from-another-agent.md> and follow the text under “Let your agent set it up”.” into Claude Code, Codex or another coding agent. You type keys and sign in yourself.
- She works with your permissions, without a sandbox, and the programs are not signed yet, so Windows and macOS warn you. [What to know first](#before-you-run-her).
- [Sample projects and films](https://jamesarslan.github.io/eva-agent-workspace/demos/), or [take over an agent’s browser](https://jamesarslan.github.io/eva-agent-workspace/demos/browser/). All use sample data. The films show 0.24.

## What you get

**Your test has the last word.** When the model says it is finished, Eva runs your command. If it fails, the model reads the output and goes on. After three failed checks she stops, says that it still fails and ends with exit code 6. You can set another number. [How the check works](https://github.com/jamesarslan/eva-agent-workspace/blob/v0.28.0/docs/commands.md#eva-run).

**One line takes it back.** `eva -c` opens the job again, and `/undo` puts your files back as they were before it, however many rounds it took. It works without Git.

**Level with Goose, on one graphics card at home.** On 56 public tasks that nobody working on Eva had read, two tries each: Eva, build of 23 December 2026, 95 of 112; Goose 1.64.0 93; a newer trial build of Eva 90. The gaps are small enough to be chance. All had the same 30B model on one RTX 5090, with an adapter by Eva’s author. 0.28.0 itself has not run these tasks yet. [Every task, and how it was measured](https://github.com/jamesarslan/eva-agent-workspace/blob/v0.28.0/docs/results.md).

**Your model, your key or your plan.** Eva finds a model server on this computer by herself: llama.cpp, vLLM, LM Studio or Ollama. An API key works too, and the service charges you. So does a ChatGPT plan, through the Codex program. With a Claude plan, Claude Code does the work, and Eva starts it and shows its steps. [Which account works where](https://github.com/jamesarslan/eva-agent-workspace/blob/v0.28.0/docs/agent-sign-ins.md). Without any of these, Eva can [download a model](https://github.com/jamesarslan/eva-agent-workspace/blob/v0.28.0/docs/local-models.md#download-your-first-model), from 2.7 GB. How well a small one repairs bugs was not measured. With a model of your own, your words and files go to no model service. Web search still sends its search words out; `--no-web` turns it off. `eva run` takes the model that you chose last in this folder, and says which one it is.

**All your computers in one place, and on your phone.** With Eva and SSH on your other Macs and Linux computers, you [start, follow and stop work there](https://github.com/jamesarslan/eva-agent-workspace/blob/v0.28.0/docs/other-computers.md) from the one in front of you. On a Windows computer you reach the chats. The same page opens in the browser of your phone, once you [connect it](https://github.com/jamesarslan/eva-agent-workspace/blob/v0.28.0/docs/server.md#step-by-step).

**Light, in Rust.** Eva in the terminal is one file of 31 MB (Goose 1.64.0: 160 MB) and takes 23 MB of memory while she waits for your words (Goose: 57 MB), on the same Linux computer. The page for your browser comes from a second program of 56 MB, which takes up to 34 MB at rest. A model on your computer or a browser needs its own on top. [How this was measured](https://github.com/jamesarslan/eva-agent-workspace/blob/v0.28.0/docs/results.md#how-light-is-eva).

**Only the agent, in your terminal?** [eva-agent-cli](https://github.com/jamesarslan/eva-agent-cli) has it alone: one program, no service in the background, no page.

## Pick a first task

Open **Agents** and choose [Try in Chat](https://jamesarslan.github.io/eva-agent-workspace/docs/first-steps/#6-pick-who-answers) for an editable example. [Tools → Setup guide](https://jamesarslan.github.io/eva-agent-workspace/docs/batteries/) shows which tasks work right away and which ones need downloads or accounts.

On a [connected computer](https://jamesarslan.github.io/eva-agent-workspace/docs/other-computers/#choose-a-model-on-another-computer), choose from the models and accounts configured there. [Allow specific reads](https://jamesarslan.github.io/eva-agent-workspace/docs/why-she-asks/#let-eva-repeat-a-read) for the conversation and [copy a link](https://jamesarslan.github.io/eva-agent-workspace/docs/web/#find-archive-and-delete-chats) to come back to it. To reach an agent from a messaging app, [connect Telegram or WhatsApp Business](https://jamesarslan.github.io/eva-agent-workspace/docs/messaging/) as the owner.

## Before you run her

- She works as you, without a sandbox. In a project she edits files and runs tests without asking, and asks before steps that look risky (without a measured judge, a new install asks before other commands too). Her rules miss things: on 25 December 2026 with the current rules, 60 of 254 known dangerous steps and 7 of 40 unseen ones ran without a question by the rules alone. `eva level safe` makes her ask before every change and command. [Safety](https://github.com/jamesarslan/eva-agent-workspace/blob/v0.28.0/docs/safety.md).
- When a program that her agents started wants to change her settings or answer her questions, she refuses. There are [known ways around it](https://github.com/jamesarslan/eva-agent-workspace/blob/v0.28.0/docs/safety.md#only-a-person-changes-eva).
- Your test decides only what it tests. The model can change tests inside the project, so keep an important one outside. Eva runs it with your permissions and without a question, also when it runs files that the model wrote. Without `--check`, “done” is the model’s word.
- `/undo` is for files, up to 5 MB each and with [other limits](https://github.com/jamesarslan/eva-agent-workspace/blob/v0.28.0/docs/commands.md#commands-and-keys-of-a-conversation), not for what a command did elsewhere.
- A hosted model gets your words and the files she reads. Web search is on and sends its words to DuckDuckGo, Parallel, Keenable or Exa: [use your own, or turn it off](https://github.com/jamesarslan/eva-agent-workspace/blob/v0.28.0/docs/web-reading.md#web-search). With an OpenRouter account or Google Vertex AI via the Google Cloud sign-in (not an API key of Google), a small second model there also sees your words and a command before some steps, unless your own model does the work. [Everything else](https://github.com/jamesarslan/eva-agent-workspace/blob/v0.28.0/docs/privacy-and-security.md).
- Eva is open source under the [MIT license](https://github.com/jamesarslan/eva-agent-workspace/blob/v0.28.0/LICENSE).
- She never updates herself, and Esc stops her. [How to remove her](https://github.com/jamesarslan/eva-agent-workspace/blob/v0.28.0/docs/maintenance.md#windows-installer-and-linux-packages).
- Eva costs nothing. Your model service may charge you.

Made by James Arslan. [All pages of the documentation](https://github.com/jamesarslan/eva-agent-workspace/blob/v0.28.0/docs/README.md) · [For agents](https://jamesarslan.github.io/eva-agent-workspace/llms.txt)
