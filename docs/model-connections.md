# Use a named account with a coding agent

For a subscription or an existing agent account, see [Agent sign-ins](agent-sign-ins.md). This page covers the OpenRouter API connection for Work.

Use this when you want OMP or FreeHand to do the work and OpenRouter Free to answer. You don't need a local model. **Agent default** keeps the agent's own setup.

## Try one file

1. On the computer running Eva, make a clean project with a single text file named `example.txt`. Write a sentence in it. Use a sentence you can share with an external model.
2. Open **Models → Model connections → Add account**. Give the account a name such as **Studio**.
3. Choose **Sign in with OpenRouter**, approve it on the provider's page and paste the one-time code into **Authorization code** within ten minutes. Alternatively, enter an OpenRouter API key in the key field. Keep both out of Chat.
4. Choose **Check**. This verifies the key. It doesn't send a prompt or guarantee that a free model is available.
5. In **Work → Start session**, choose that project, **OMP**, its default preset, **Studio** and **Ask for everything**. Leave Advisor off. Enter `Read example.txt and quote the first sentence.` Review the settings and start.
6. Compare the reply with the sentence you wrote. The read can run without a prompt. To try approvals, ask OMP to copy the sentence into a new file. Review the path and proposed change, then choose **Approve** or **Deny**.

You can also begin in **Chat**. Select the coding agent, account and project. Choose **Review in Work**. Eva brings your draft to the launcher. Only starting the session sends it. Existing Chat history stays in Chat. Use plain messages in a connected session. For an agent's own slash commands, choose **Agent default** in a new session.

## What runs where

![An example Work session with OMP, the Default preset and the Studio account](images/work-connection.png)

| Choice | What to expect |
| --- | --- |
| Agent default | Your usual agent, preset and sign-in on the computer running Eva. |
| OMP with a named connection | A separate profile with read, write and edit tools. OMP asks Eva about each tool. Eva applies the session's trust rules. Use the standalone program on Windows, with `omp.exe` on PATH or its full path in `WB_OMP_BIN`. |
| FreeHand with a named connection | A separate FreeHand profile. Its commands can run **without asking**. Available only on macOS, Linux or inside WSL when Eva runs there too, the computer is already on Turbo and the session uses Experienced engineer. |
| Eva Native | A separate choice with its own [model order and tool behavior](work.md#presets). |

Connected sessions require the default preset and Advisor off. A project that requires a sandbox keeps that requirement. Use **Agent default** if your settings are incompatible. OMP also checks for local environment and agent configuration files. Use a clean project for the example. Keep your original project's settings intact.

## What you share

A connected session sends prompts, relevant conversation history and tool results to the selected API. Review the project before granting file access. Eva keeps the API key in the host's system credential vault. The agent gets a temporary local connection for that session. No vendor subscription sign-in is imported. A separate profile doesn't isolate files or commands from the operating system.

Eva asks [OpenRouter Free](https://openrouter.ai/docs/guides/routing/routers/free-models-router) for `openrouter/free` with zero prompt, completion and request price limits. The underlying free model can change between requests. A busy service, unsupported tool or rate limit can stop a turn. Eva won't try another account or a paid fallback. Check [OpenRouter's sign-in guide](https://openrouter.ai/docs/guides/overview/auth/oauth) for the provider's authorization steps.

## Manage a connection

- **Saved** means the account is configured. Listing accounts leaves the system vault closed. Choose **Check** to verify the key. If the vault is locked, unlock it and check again. Eva verifies the account before sending work.
- Older versions of Eva cannot honor a named connection. Before downgrading, finish connected sessions and back up your data. Use a matching version of Eva to resume them.
- **Reconnect** updates the same named connection. Review which account you are authorizing, then resume the original session. Eva checks the connection and verifies the conversation before sending new input.
- **Remove** forgets a managed connection in Eva. It doesn't delete conversations or revoke the provider's key. A new account with the same name has a different identity.
- If a connection says **CLI**, it comes from an eligible active OpenRouter Free lane stored in the system vault. Change it in the CLI.

## When Work stops

Read the last completed step before sending another prompt. **Resume** uses the same account. **Review new session** carries only your unsent draft and the launch settings into a new review. A new session starts without the old conversation.

| What you see | Next step |
|---|---|
| Payment required (402) | Check the account's credits and spending limits with the provider. |
| Rate limit (429) | Respect any suggested wait. A later request may still reach a limit. |
| Sign-in rejected or access denied | Check the selected account in Models. A permission problem can require a change at the provider. |
| Timeout or service unavailable | Check connectivity and completed work before deciding whether to retry. |

Using an OpenRouter connection in Work does not attach Eva's plugin accounts. For a live repository lookup, open Eva Native Chat with the approved GitHub plugin. Name the repository and say whether you want the last push, commit or published release.
