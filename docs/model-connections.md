# Use a named account with a coding agent

Save a model once in **Models** and use it with **Eva Native** or **OMP** in Chat and Work. **Pi** can use a saved model in Chat. **FreeHand** can use a saved model in Work when the computer and session allow it. A subscription stays with the agent you signed in to. See [Agent sign-ins](agent-sign-ins.md) for those accounts.

## Choose a model

1. Open **Models → Routing & Accounts → Add account or provider**.
2. Choose **OpenRouter** or **OpenAI-compatible server**. Name the connection, enter the model ID and select the reasoning effort your provider supports. **Auto** leaves the effort to the model.
3. Enter the key in the key field. For a compatible server, enter the API base URL too. A server running on the computer that hosts Eva can use **My local server needs no API key** with `localhost`, `127.0.0.1` or `[::1]`. Remote servers require HTTPS and a key.
4. Choose **Use by default with compatible agents** to apply this connection to new sessions, then **Save & connect**. To give one agent a different default, use **Models → Agents & Defaults**.
5. Check the selected account in Chat or Work. Send a short message. Changing accounts in a conversation can share its history with a different provider. Review the destination when Eva asks.

The model ID determines which model the provider receives. The same model can appear under two accounts. Eva keeps their identities separate. Paid models may use your provider credits. Choose `openrouter/free` for the free router or follow the example below.

## Import an OpenRouter key from this device

Choose **Choose .txt key file** instead of pasting. Select a plain text file up to 8 KiB containing just your OpenRouter key. Use **Clear file** to cancel. Eva reads it when you save, checks the format and sends only the key with the account settings. The original file stays on your device. Eva does not show the key or save it in browser storage. Only the provider can confirm that a key is active.

Use a trusted device and server. Import requires HTTPS when you access Eva remotely. HTTPS protects the transfer. It cannot protect a key on a compromised computer.

## Try one file

1. On the computer running Eva, make a clean project with a single text file named `example.txt`. Write a sentence in it. Use a sentence you can share with an external model.
2. Open **Models → Model connections → Add account**. Give the account a name such as **Studio**.
3. Choose **Sign in with OpenRouter**, approve it on the provider's page and paste the one-time code into **Authorization code** within ten minutes. Alternatively, enter an OpenRouter API key in the key field. Keep both out of Chat.
4. Choose **Check**. This verifies the key. It doesn't send a prompt or guarantee that a free model is available.
5. In **Work → Start session**, choose that project, **OMP**, its default preset, **Studio** and **Ask for everything**. Leave Advisor off. Enter `Read example.txt and quote the first sentence.` Review the settings and start.
6. Compare the reply with the sentence you wrote. The read can run without a prompt. To try approvals, ask OMP to copy the sentence into a new file. Review the path and proposed change, then choose **Approve** or **Deny**.

In **Chat**, you can send directly with Eva Native, OMP or Pi. For a Work-only choice, **Review in Work** brings your draft to the launcher. Only starting that session sends it. Existing Chat history stays in Chat. Use plain messages in a connected session. For an agent's own slash commands, choose **Agent default** in a new session.

## What runs where

![An example Work session with OMP, the Default preset and the Studio account](images/work-connection.png)

| Choice | What to expect |
| --- | --- |
| Agent default | Your usual agent, preset and sign-in on the computer running Eva. |
| Pi in Chat | Select an API connection. Each turn starts in a temporary empty folder. Pi ignores project settings and has no built-in file or shell tools. Only tools you explicitly share with Pi in Plugins are eligible. |
| OMP in Chat | A private model profile with built-in tools disabled. Only plugin tools explicitly approved and shared with OMP Chat can be offered. |
| OMP in Work with a named connection | A separate profile with read, write and edit tools. OMP asks Eva about each tool. Eva applies the session's trust rules. Use the standalone program on Windows, with `omp.exe` on PATH or its full path in `WB_OMP_BIN`. |
| FreeHand with a named connection | A separate FreeHand profile. Its commands can run **without asking**. Available only on macOS, Linux or inside WSL when Eva runs there too, the computer is already on Turbo and the session uses Experienced engineer. |
| Eva Native | Select a saved connection in Chat or a named model in Work. See [model order and tool behavior](work.md#presets). |

Install Pi on the computer running Eva. Eva looks for the `pi` executable on PATH or at the full path in `WB_PI_BIN`. Windows requires a standalone `pi.exe`. Pi Chat does not use a Pi sign-in or run inside projects that require a sandbox. Choose another agent for these projects.

Named OMP and FreeHand sessions in Work require the default preset and Advisor off. A project that requires a sandbox keeps that requirement. Use **Agent default** if your settings are incompatible. OMP also checks for local environment and agent configuration files. Use a clean project for the example. Keep your original project's settings intact.

## What you share

A connected session sends prompts, relevant conversation history and tool results to the selected API. Review the project before granting file access. Eva stores the API key in the host's credential vault. Pi, OMP and FreeHand get a temporary local connection for that session. A keyless local connection needs no vault entry. A separate profile doesn't isolate files or commands from the operating system.

When you choose the free router, Eva asks [OpenRouter Free](https://openrouter.ai/docs/guides/routing/routers/free-models-router) for `openrouter/free` with zero prompt, completion and request price limits. The underlying free model can change between requests. A busy service, unsupported tool or rate limit can stop a turn. Eva won't try another account or a paid fallback. Check [OpenRouter's sign-in guide](https://openrouter.ai/docs/guides/overview/auth/oauth) for the provider's authorization steps.

## Manage a connection

- **Saved** means the account is configured. Listing accounts leaves the system vault closed. Choose **Check** to verify an OpenRouter key or check saved settings for a compatible server. Send a short message to test that server. If the vault is locked, unlock it and check again.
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
