# Use a named account with a coding agent

Save a model once in **Models** and use it with **Eva Native** or **OMP** in Chat and Work. **Pi** can use a saved model in Chat. **FreeHand** can use a saved model in Work when the computer and session allow it. A subscription stays with the agent you signed in to. See [Agent sign-ins](agent-sign-ins.md) for those accounts.

## Choose a model

Open **Models** and search by model ID, provider or preset name. Choose **Use in Chat** to keep your draft, or set a default for new OMP projects. For a live OMP session, see [Change models during a session](work.md#change-models-during-a-session).

An unavailable preset keeps its original IDs. Connect the missing provider or add the exact model to OMP on this computer. Eva checks the actual selection again before sending a prompt.

## Add a provider

1. Open **Models → Overview → Add provider**. For a service on this computer, see [Local models](local-models.md).
2. Choose **OpenRouter API** or **OpenAI & compatible APIs**. For the latter, select a **Service**. Name the connection and enter a model ID your account can use.
3. For OpenRouter, choose **Sign in with OpenRouter**, paste a key or choose its text file. For a hosted service, enter its own API key. For **Local or custom server**, enter the API base URL and key. **Auto** leaves reasoning effort to the model.
4. Choose **Use as default** before starting sign-in, or before **Save & connect** when using a key. To give one agent a different default, use **Models → Agents & Defaults**.
5. Check the selected account in Chat or Work. Send a short message. Changing accounts in a conversation can share its history with a different provider. Review the destination when Eva asks.

The model ID determines which model the provider receives. The same model can appear under two accounts. Eva keeps their identities separate. Paid models may use your provider credits. Choose `openrouter/free` for the free router or follow the example below.

If someone changes defaults while the form or sign-in is open, Eva saves the new connection and keeps the newer choices. Review them in **Models**. You can still select the new account for one chat or choose **Make default**.

## Move your setup

In **Models → Transfer setup**, export a file, then open it in Eva on the other computer. Review the proposed additions, conflicts and accounts that need attention before applying the changes. Check the names and model IDs before sharing this file.

Choose **Set up** next to a missing app to open its connection form. If the file also adds presets, apply those first. The **From transfer** filter keeps the other apps together in Plugins. Sign in and choose permissions on this computer.

```sh
eva preset export setup.json
eva preset import setup.json
eva preset import setup.json --apply
```

Eva keeps existing presets and matches compatible API models to accounts by provider and name. A preset can refer to a model that the destination computer has not installed. Sign in through the agent on that computer and reconnect any missing tools. The file contains no subscription tokens, API keys or permission grants.

### Use another model on the same account

1. In **Models → Overview**, find your account under **Model connections** and choose **Add model**.
2. Enter a model ID or choose one of the available models. OpenRouter also accepts a model page link. Give the choice a distinct name for Chat and Work. Set the reasoning effort if offered.
3. Choose **Save model**. It appears under the original account. Pick it for one session or choose **Make default** separately.

The new model uses the same server, authorization, billing and limits. You do not need to enter the key or sign in again. Saving does not contact the provider or change defaults. The provider may charge for use. You can save the same model again with a different effort. For separate billing, add another account.

**Add model** appears on supported original connections. For an agent subscription, use [Agent sign-ins](agent-sign-ins.md). The **OpenRouter Free** shortcut is fixed to the free router. An OpenRouter API account set up with a free model accepts only `openrouter/free` or model IDs ending in `:free`. To use paid models, add a separate OpenRouter API account with a paid model.

### Use a hosted API or your own server

The **Service** menu has fixed destinations for [OpenAI](https://developers.openai.com/api/reference/resources/chat/subresources/completions/methods/create), [Groq](https://console.groq.com/docs/openai), [Mistral](https://docs.mistral.ai/inference/conversations/chat-completion) and [Together](https://docs.together.ai/docs/inference/openai-compatibility). Use a model that supports Chat Completions. Check its tool support before using plugins. Eva leaves effort on automatic for these services. Switching services clears the entered key, model and default choice.

[OpenAI bills API usage separately from ChatGPT](https://help.openai.com/en/articles/9039756-billing-settings-in-chatgpt-vs-platform). To use your subscription, see [Agent sign-ins](agent-sign-ins.md). To add a second API account, give it a different name. Saving the account does not test the model.

For **Local or custom server**, use the server's base URL ending in `/v1` or the full endpoint ending in `/chat/completions`. Changing that address resets the model, key and default choice. A server running on the computer that hosts Eva can use **My local server needs no API key** with `localhost`, `127.0.0.1` or `[::1]`. Remote servers require HTTPS and a key.

### Sign in to OpenRouter without handling a key

Set the account name, model, effort and default first. **Sign in with OpenRouter** opens a review. **Cancel** returns to those choices and clears private inputs. Eva ignores any key file during browser sign-in.

- On a local computer, keep Eva open and select **This browser → Continue to OpenRouter**. Approve the request in the new tab. The original tab saves the account and reports whether it worked. This option needs the built-in app at `localhost` or `127.0.0.1` and two tabs in the same browser profile.
- For a server, another device or a browser that blocks tab communication, choose **Paste a code** when offered. Approve on the provider's page, paste the single-use code into Eva's **Authorization code** field and choose **Complete sign-in** within ten minutes.
- **Suggest $5 for one day** asks OpenRouter to prefill a $5 key limit and one-day expiry. Check both on the provider's page before approving. You can change them there. Eva cannot enforce them. Creating a key and buying credits are separate actions.

The **OpenRouter Free** shortcut is for a separate free-router account. It does not replace the default without your choice.

In the sample workspace, choose **Preview OpenRouter** and **Add example account** to try the same choices with an example name and a public model ID. For other API services, choose **Add example**. These settings live in preview memory only. The sample forms do not collect keys or connect to a provider.

### Find an OpenRouter model

In the OpenRouter form, choose **Browse models** and search by name or ID. This requests the public list without a key or a prompt. Check the context size, tool support and listed prices before you select a model. These are provider estimates. An individual request can have additional costs or restrictions.

You can also paste a model ID or an OpenRouter model page into the model field. For example, the format `https://openrouter.ai/demo/coder?reasoningEffort=max` selects `demo/coder` and sets effort to **Max**. Use an actual model your account supports. Keep the key in the separate key field. If the list is unavailable, you can still enter the ID.

## Import an OpenRouter key from this device

Choose **Choose .txt key file** instead of pasting. Select a plain text file up to 8 KiB containing just your OpenRouter key. Use **Clear file** to cancel. Eva reads it when you save, checks the format and sends only the key with the account settings. The original file stays on your device. Eva does not show the key or save it in browser storage. Only the provider can confirm that a key is active.

Use a trusted device and server. Import requires HTTPS when you access Eva remotely. HTTPS protects the transfer. It cannot protect a key on a compromised computer.

## Try one file

1. On the computer running Eva, make a clean project with a single text file named `example.txt`. Write a sentence in it. Use a sentence you can share with an external model.
2. Open **Models → Model connections → OpenRouter Free**. Give the account a name such as **Studio**.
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
| Pi in Chat with a shared model | Select an API connection. Each turn starts in a temporary empty folder. Pi ignores project settings and has no built-in file or shell tools. Only tools you explicitly share with Pi in Plugins are eligible. |
| OMP in Chat | A private model profile with built-in tools disabled. Only plugin tools explicitly approved and shared with OMP Chat can be offered. |
| OMP in Work with a named connection | A separate profile with read, write and edit tools. You can also pick individual project tools at launch. OMP asks Eva about each tool. Eva applies the session's trust rules. Use the standalone program on Windows, with `omp.exe` on PATH or its full path in `WB_OMP_BIN`. |
| FreeHand with a named connection | A separate FreeHand profile. Its commands can run **without asking**. Available only on macOS, Linux or inside WSL when Eva runs there too, the computer is already on Turbo and the session uses Experienced engineer. |
| Eva Native | Select a saved connection in Chat or a named model in Work. See [model order and tool behavior](work.md#presets). |

Install Pi on the computer running Eva. Eva looks for the `pi` executable on PATH or at the full path in `WB_PI_BIN`. On Windows use the standalone `pi.exe` or the [official Pi installer](https://pi.dev/) with Node.js in its default layout. Choose **Recheck** in Models after installation. On supported macOS and Linux hosts, **Add sign-in** also offers [ChatGPT with Pi](agent-sign-ins.md) for Chat. This separate sign-in needs an explicit model and does not receive Eva plugin tools. Choose a different agent for projects that require a sandbox.

Named OMP and FreeHand sessions in Work require the default preset and Advisor off. A project that requires a sandbox keeps that requirement. Use **Agent default** if your settings are incompatible. OMP also checks for local environment and agent configuration files. Use a clean project for the example. Keep your original project's settings intact.

## What you share

A connected session sends prompts, relevant conversation history and tool results to the selected API. Review the project before granting file access. Eva stores the API key in the host's credential vault. Pi, OMP and FreeHand get a temporary local connection for that session. A keyless local connection needs no vault entry. A separate profile doesn't isolate files or commands from the operating system.

When you choose the free router, Eva asks [OpenRouter Free](https://openrouter.ai/docs/guides/routing/routers/free-models-router) for `openrouter/free` with zero prompt, completion and request price limits. The underlying free model can change between requests. A busy service, unsupported tool or rate limit can stop a turn. Eva won't try another account or a paid fallback. Check [OpenRouter's sign-in guide](https://openrouter.ai/docs/guides/overview/auth/oauth) for the provider's authorization steps.

## Manage a connection

- **Saved** means the account is configured. Listing accounts leaves the system vault closed. Choose **Check** to verify an OpenRouter key or check saved settings for a compatible server. Send a short message to test that server. If the vault is locked, unlock it and check again.
- Older versions of Eva cannot honor a named connection. Before downgrading, finish connected sessions and back up your data. Use a matching version of Eva to resume them.
- **Reconnect** updates the same named connection. Review which account you are authorizing, then resume the original session. Eva checks the connection and verifies the conversation before sending new input.
- **Remove** forgets a managed connection in Eva. It doesn't delete conversations or revoke the provider's key. A new account with the same name has a different identity.
- **Remove model** forgets just that choice. Other models on the same account stay available. Select another model for sessions that used it. Remove the added models individually before removing their account.
- If a connection says **CLI**, it comes from an eligible active OpenRouter Free lane stored in the system vault. Change it in the CLI.

## When Work stops

Read the last completed step before sending another prompt. **Resume** uses the same account. **Review new session** carries only your unsent draft and the launch settings into a new review. A new session starts without the old conversation.

| What you see | Next step |
|---|---|
| Payment required (402) | Check the account's credits and spending limits with the provider. |
| Rate limit (429) | Respect any suggested wait. A later request may still reach a limit. |
| Sign-in rejected or access denied | Check the selected account in Models. A permission problem can require a change at the provider. |
| Timeout or service unavailable | Check connectivity and completed work before deciding whether to retry. |

## Use one project tool

Open **Plugins**. Choose the account, allow the project and share only the tools you need with OMP. In **Work → Start session**, select that project, OMP and your shared model. Review the available tools and select the ones for this session. A saved model alone grants no tools. Starting a new session requires a fresh selection. See [Work](work.md) for restrictions.

For a repository lookup in Chat, enable the GitHub plugin for your selected agent. Name the repository and ask for the last push, commit or published release.
