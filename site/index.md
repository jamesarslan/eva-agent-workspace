# Eva 0.32.0 (public beta)

[Choose access for one session](https://jamesarslan.github.io/eva-agent-workspace/docs/work/#starting-a-session) · [Review what a bot learns while idle](https://jamesarslan.github.io/eva-agent-workspace/docs/web/#project-assistants-and-dream-mode) · [Link a dedicated WhatsApp number](https://jamesarslan.github.io/eva-agent-workspace/docs/messaging/#use-a-linked-whatsapp-device)

[Connect an MCP server](https://github.com/jamesarslan/eva-agent-workspace/blob/v0.32.0/docs/plugins.md#native-tool-calls) to use it from Eva Native. Open a tool step in Work to inspect its saved input and output.

Give Eva a bug and a test. When the model says the work is done, Eva runs the test. If it fails, Eva sends the result back to the model and tries again. If the last check fails, Eva tells you.

[Download v0.32.0](https://github.com/jamesarslan/eva-agent-workspace/releases/tag/v0.32.0) · [Install on macOS, Windows or Linux](https://jamesarslan.github.io/eva-agent-workspace/guide/) · [Watch the 36-second example](https://jamesarslan.github.io/eva-agent-workspace/#film)

## Why a separate test helps

Three tests passed, but the model missed a rounding rule. After a 5% discount, a price of 1,010 cents becomes 959.5 cents. This project rounds half a cent down to 959. An independent check caught the mistake. Eva tried again and the second fix passed.

In a trusted project with an npm test script, try

```sh
eva run --check "npm test" "Fix the bug that makes the test fail. Leave the test unchanged."
```

The default limit is three checks. After the last failed check the command exits with code 6. The check runs with your permissions, even when it runs code Eva changed. Keep important checks outside the project. [See the command reference](https://jamesarslan.github.io/eva-agent-workspace/docs/commands/#eva-run) or [try a small example](https://jamesarslan.github.io/eva-agent-workspace/docs/first-steps/#a-small-bug-to-repair).

Use `eva -c` to return to the conversation. `/undo` shows which files Eva can restore. One undo can cover multiple rounds of a checked task. [Read the limits](https://jamesarslan.github.io/eva-agent-workspace/docs/commands/#commands-and-keys-of-a-conversation) and keep your work in version control.

## Pick a package and a model

- The [workspace](https://jamesarslan.github.io/eva-agent-workspace/guide/) includes the terminal command, browser interface and background service. On macOS, [enable the terminal command](https://jamesarslan.github.io/eva-agent-workspace/guide/#mac-terminal) in the app.
- The [standalone terminal agent](https://github.com/jamesarslan/eva-agent-cli) runs without the service. Choose one package. Both provide `eva`.
- [Connect a local model](https://jamesarslan.github.io/eva-agent-workspace/docs/local-models/) through llama.cpp, vLLM, LM Studio or Ollama. You can also use an API or a [supported account](https://jamesarslan.github.io/eva-agent-workspace/docs/agent-sign-ins/). Your provider may charge for use.
- To hand work to Eva from another coding agent, see the [handoff guide](https://jamesarslan.github.io/eva-agent-workspace/docs/use-eva-from-another-agent/). Enter credentials yourself in the appropriate sign-in flow.

## Use the workspace

Open **Agents** and choose [Try in Chat](https://jamesarslan.github.io/eva-agent-workspace/docs/first-steps/#6-pick-who-answers) for an editable example. [Tools → Setup guide](https://jamesarslan.github.io/eva-agent-workspace/docs/batteries/) shows which tasks need downloads or accounts.

Start a Work session on [Windows](https://jamesarslan.github.io/eva-agent-workspace/docs/other-computers/#windows), macOS or Linux over SSH. Choose an account and model configured on the [connected computer](https://jamesarslan.github.io/eva-agent-workspace/docs/other-computers/#choose-a-model-on-another-computer). Its sign-ins stay there.

Choose **Read only** with Eva Native project tools to inspect a project without edits or commands. In the launcher, leave **Save as project defaults** off to try settings once. **Allow everything** is revocable and cannot become the project default.

After your first message, [copy a link](https://jamesarslan.github.io/eva-agent-workspace/docs/web/#find-archive-and-delete-chats) to return to the chat in a signed-in browser. [Allow specific reads](https://jamesarslan.github.io/eva-agent-workspace/docs/why-she-asks/#let-eva-repeat-a-read) for a conversation where the approval card offers that choice.

In **Settings → Messaging**, connect Telegram or WhatsApp Business. On Unix, you can also [link a dedicated WhatsApp number](https://jamesarslan.github.io/eva-agent-workspace/docs/messaging/#use-a-linked-whatsapp-device) through a local bridge. Approved senders get separate chats and can ask for a chart or PDF. Use Eva’s signed-in browser for approvals.

[Sample projects and older films](https://jamesarslan.github.io/eva-agent-workspace/demos/) · [Practice taking over a browser](https://jamesarslan.github.io/eva-agent-workspace/demos/browser/) · [Pictures of the workspace](https://jamesarslan.github.io/eva-agent-workspace/#inside-eva)

## Before you run Eva

- Eva normally works with your user permissions. The operating system sandbox is optional. [Permission rules](https://jamesarslan.github.io/eva-agent-workspace/docs/safety/) can miss risky steps. In a December test of the fixed rules, 60 of 254 known dangerous steps and 7 of 40 previously unseen ones ran without a question. [Read the results](https://jamesarslan.github.io/eva-agent-workspace/docs/results/).
- Hosted models can receive prompts, history and tool output. Built-in web search can send search terms outside your computer even when the model runs locally. `--no-web` turns off the built-in web tools for one CLI run or chat. [Web settings](https://jamesarslan.github.io/eva-agent-workspace/docs/web-reading/#web-search) · [Privacy details](https://jamesarslan.github.io/eva-agent-workspace/docs/privacy-and-security/)
- Eva’s source is available under the [MIT license](https://github.com/jamesarslan/eva-agent-workspace/blob/v0.32.0/LICENSE). Other software, model weights and provider services retain their own terms.
- The public beta can still change. Unsigned downloads can trigger system warnings. [Check the download](https://github.com/jamesarslan/eva-agent-workspace/releases/download/v0.32.0/SHA256SUMS) · [Update or remove Eva](https://jamesarslan.github.io/eva-agent-workspace/docs/maintenance/)

## What was measured

Two development builds of Eva passed 95 and 90 of 112 attempts on 56 public tasks. Goose 1.64.0 passed 93. All three used the same local 30B model on one RTX 5090. The differences are too small to establish a winner. The study did not test v0.32.0. [Every task and how it was measured](https://jamesarslan.github.io/eva-agent-workspace/docs/results/)

[Documentation](https://jamesarslan.github.io/eva-agent-workspace/docs/) · [Reading guide for agents](https://jamesarslan.github.io/eva-agent-workspace/AGENTS.md) · [Short index](https://jamesarslan.github.io/eva-agent-workspace/llms.txt) · [Full reference](https://jamesarslan.github.io/eva-agent-workspace/llms-full.txt)

## Short demonstrations

- [The rounding bug three tests missed](https://jamesarslan.github.io/eva-agent-workspace/#film) · [English transcript](https://jamesarslan.github.io/eva-agent-workspace/assets/check-again-en.txt) · [Svensk text](https://jamesarslan.github.io/eva-agent-workspace/assets/check-again-sv.txt). This is an illustrated replay of one earlier run.
- [Choose a computer and a model](https://jamesarslan.github.io/eva-agent-workspace/#choose-a-machine) · [English steps](https://jamesarslan.github.io/eva-agent-workspace/assets/choose-a-machine-en.txt) · [Steg på svenska](https://jamesarslan.github.io/eva-agent-workspace/assets/choose-a-machine-sv.txt). The interface shows a draft with sample computers. No message is sent.
