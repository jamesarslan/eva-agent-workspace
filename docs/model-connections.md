# Use a named account with a coding agent

Save a model once in **Models** and use it with **Eva Native** or **OMP** in Chat and Work. **Pi** can use a saved model in Chat. **FreeHand** can use a saved model in Work when the computer and session allow it. A subscription stays with the agent you signed in to. See [Agent sign-ins](agent-sign-ins.md) for those accounts.

## Choose a model

The same menu of models opens everywhere you choose one: beside **Send** in Chat, in **Start a Work session**, in a running session, for an agent, for a routine and for the defaults on the Models page. It lists the models of all your accounts, in groups with the name of the account.

| In the menu | What it does |
| --- | --- |
| Search | Finds a model by its name, its ID, its provider or its account. It also finds models that are switched off. |
| **Filter** | Combines choices such as **Subscriptions**, **No known issue**, favourites, free models and supported features. |
| **All providers** | Shows the models of one account. |
| The star | Puts a model in **Favourites** at the top. |
| The arrow at the end of a row | Opens the levels of that model, and **Thinking** when it can be switched off. On a phone, tap it. |
| **Refresh models** | Asks your accounts which models they have now. It shows when that was last done. |
| **Add custom model…** | Adds a model by its ID. **Check** sends one small request with it. Nothing is sent before you press it. |
| **Edit models…** | Switches the models of an account on or off in the menu. A model that is off still works where it is in use. Where supported, **Check** tests one model without changing the switch or default. |

**Subscriptions** shows plan accounts such as ChatGPT, Claude and Google AI. **No known issue** uses the saved state of accounts on this computer. It sends no prompt and cannot confirm the remaining quota. A provider can list models even after an account reaches its limit. Eva keeps that warning after a list refresh.

To try a listed model with a key or a server of your own, choose **Edit models → Check**. Review the model ID and account, then choose **Send check**. The provider may charge for this short request. Subscription programs keep their own sign-ins. Free-only OpenRouter accounts accept only `openrouter/free` and IDs ending in `:free`, even for a check.

On a keyboard, the arrow keys move through the list, Enter takes the model, the right arrow opens the levels and Escape closes the menu.

You choose only the model. Eva takes the program that can use the account, and the group says which one, for example **runs in Claude Code**. To fix another program for one model in a chat, open the arrow of its row and look for **Runs in**. In Work, open **Agent program** in the launcher.

An OpenRouter account offers hundreds of models. Eva switches on a short first choice of them, and every other one is in **Edit models**. When a list is older than a day, opening the menu asks for a new one. Eva keeps your choices on its own computer, so every browser shows the same menu. In a terminal, [`eva models menu`](commands.md#the-models-of-your-accounts) shows it.

An OMP preset that is not available keeps its original IDs. Connect the missing provider or add the exact model to OMP on this computer. Eva checks the actual selection again before sending a prompt.

## Read the Models page

- **Default model** is what new chats and new Work sessions start with. A project keeps the choice you saved for it. If you later choose a default account, or a default for the same agent program under **Advanced**, Work follows that newer choice.
- **Accounts** has one row for each account, with the number of its models in the menu. **Edit models** changes that number. The account that holds the default says so, for example **Default for chats**. The rest is behind **Manage**. **Saved** means the settings are stored. It does not mean that a provider accepted the key. An account that is signed out or has lost its key moves to **Needs sign-in**. When an account did not answer, its row says why and when, and the button that repairs it stands in front.
- **This computer** counts the models that run here. **Open** leads to [Local models](local-models.md).
- **Accounts of OMP** groups two or more providers that OMP lists. Eva reads that list from OMP when you press **Refresh models**, or when you open the menu and the list is older than a day. It keeps the list until the next time. If OMP finds no models, check its providers and press **Refresh models** again. A signed-out plan no longer hides a working OMP provider.
- **If it does not answer, the next one takes over** is the list below the default for chats, in order. **Make default**, the arrows and the switch of each row change it in place. While nobody chose, one line asks instead: **Let** the next model **take over**. See [What answers, and what takes over](models-and-lanes.md#what-answers-and-what-takes-over). It appears when there is more than one model that could answer.
- **Advanced** opens **Agent programs**, **Presets and all models** and **Transfer setup**.
- **Add an account** lists subscriptions, API services and local servers.

**Found on this computer** appears when Eva sees something you have not added yet.

| What Eva found | What one click does |
| --- | --- |
| Codex, Claude Code or OMP | **Use** links the sign-in already on this computer and asks the agent to check it. Opening the page does not ask the agent. |
| Antigravity | **Use in Chat** selects it. Antigravity keeps one sign-in, so there is no profile to add. |
| An API key in the environment | **Use this key** opens the account form with the key filled in by name. See [Use a key from the environment](#use-a-key-from-the-environment). |
| A running model server | **Use** saves its model. The first model becomes the default, a later one leaves your defaults alone. Eva asks which model if the server offers several. The scan looks only at this computer. |

## Add a provider

1. Open **Models → Add an account**. For a service on this computer, see [Local models](local-models.md).
2. Choose **OpenRouter API**, **Anthropic API**, **Gemini API** or **OpenAI & compatible APIs**. For the last one, select a **Service**. Name the connection and enter a model ID your account can use.
3. For OpenRouter, choose **Sign in with OpenRouter**, paste a key or choose its text file. For a hosted service, enter its own API key. For **Local or custom server**, enter the API base URL and key. **Auto** leaves reasoning effort to the model. With [your own server](models-and-lanes.md#your-own-model-server), it lets Eva pick a middle level, and **Model’s own** leaves it to the model. The [effort table](models-and-lanes.md#effort-levels) lists what each service takes.
4. Choose **Use as default** before starting sign-in, or before **Save & connect** when using a key. To give one agent a different default, use **Models → Advanced → Agent programs**.
5. Check the selected account in Chat or Work. Send a short message. Changing accounts in a conversation can share its history with a different provider. Review the destination when Eva asks.

The model ID determines which model the provider receives. The same model can appear under two accounts. Eva keeps their identities separate. Paid models may use your provider credits. Choose `openrouter/free` for the free router or follow the example below.

If someone changes defaults while the form or sign-in is open, Eva saves the new connection and keeps the newer choices. Review them in **Models**. You can still select the new account for one chat, or open **Manage** beside it and choose **Make default for chats**.

## Move your setup

In **Models → Advanced → Transfer setup**, export a file, then open it in Eva on the other computer. Review the proposed additions, conflicts and accounts that need attention before applying the changes. The file holds no keys, so add each named account there first, with the same name, and import the file again: then its models and choices fit. Check the names and model IDs before sharing this file.

| In the file | What import does |
| --- | --- |
| OMP presets and OMP's default roles | Adds a preset when OMP has none with that name, and the default roles when OMP has none. |
| Saved API models | Adds them to an account with the same provider and name. |
| Models, backups and helpers chosen for an agent | Adds them when an agent with that name exists, has no models of its own and each model works here. |
| Models from Eva's settings, Google Vertex models, the first native model and the Chat agent | Lists the ones this computer does not have. You add them yourself because the file has no address, key or Google Cloud project. A model from Eva's settings appears by its ID when its name has characters that a setup file does not allow, such as `:` or `/`. |
| Names of sign-ins, plugins, skills and tools | Lists what is missing. |

**Missing or different on this computer** shows which providers, accounts and plugins to set up before you apply anything. Files from older versions of Eva still work.

Choose **Set up** next to a missing app to open its connection form. If the file also adds presets, apply those first. The **From transfer** filter keeps the other apps together in Plugins. Sign in and choose permissions on this computer.

```sh
eva preset export setup.json
eva preset import setup.json
eva preset import setup.json --apply
```

Eva keeps existing presets and matches compatible API models to accounts by provider and name. A preset can refer to a model that the destination computer has not installed. Sign in through the agent on that computer and reconnect any missing tools. The file contains no subscription tokens, API keys, server addresses, Google Cloud project names or permission grants.

### Use another model on the same account

Choose any model of the account in the menu. If the model you want is not there, choose **Edit models** on the row of the account and switch it on.

If the account does not list it at all, choose **Add custom model…**, enter the ID as the provider writes it and choose **Add model**. **Check** first sends one small request to see whether the model answers. The provider may charge for it.

Every model of an account uses the same server, authorization, billing and limits. You do not need to enter the key or sign in again. For separate billing, add another account. The **OpenRouter Free** choice is fixed to the free router. An OpenRouter API account set up with a free model accepts only `openrouter/free` or model IDs ending in `:free`. To use paid models, add a separate OpenRouter API account with a paid model.

### Use a hosted API or your own server

The **Service** menu has fixed destinations for [OpenAI](https://developers.openai.com/api/reference/resources/responses), [Groq](https://console.groq.com/docs/openai), [Mistral](https://docs.mistral.ai/inference/conversations/chat-completion) and [Together](https://docs.together.ai/docs/inference/openai-compatibility). Use a model that supports Chat Completions, or Responses for OpenAI. Check its tool support before using plugins. A new account starts with automatic effort. Where the levels of a model are known, choose one in the menu of models. Switching services clears the entered key, model and default choice.

[OpenAI bills API usage separately from ChatGPT](https://help.openai.com/en/articles/9039756-billing-settings-in-chatgpt-vs-platform). To use your subscription, see [Agent sign-ins](agent-sign-ins.md). To add a second API account, give it a different name. Saving the account does not test the model.

With **Anthropic API** and **OpenAI**, Eva Native uses the service's own interface, with effort levels, PDFs and a cache. See [How Eva uses your Claude and ChatGPT](models-and-lanes.md#how-eva-uses-your-claude-and-chatgpt). OMP and Pi, and small requests of Eva such as a check, use chat completions. Anthropic offers [those](https://platform.claude.com/docs/en/cli-sdks-libraries/libraries/openai-sdk) as a way to test and compare models. API billing is separate from a Claude plan. For a Claude plan, use Claude Code. **Gemini API** uses Google's [OpenAI-compatible address](https://ai.google.dev/gemini-api/docs/openai). It is separate from Antigravity and from [Vertex AI](models-and-lanes.md#gemini-on-google-vertex-ai). Both forms suggest a model that you can change.

For **Local or custom server**, use the server's base URL ending in `/v1` or the full endpoint ending in `/chat/completions`. Changing that address resets the model, key and default choice. A server running on the computer that hosts Eva can use **My local server needs no API key** with `localhost`, `127.0.0.1` or `[::1]`. Remote servers require HTTPS and a key.

### Use a key from the environment

Eva looks for these names: `OPENROUTER_API_KEY`, `OPENAI_API_KEY`, `ANTHROPIC_API_KEY`, `GEMINI_API_KEY`, `GROQ_API_KEY`, `MISTRAL_API_KEY`, `TOGETHER_API_KEY`, `DEEPSEEK_API_KEY` and `XAI_API_KEY`. The page shows the name only, never the value.

Choose **Use this key** beside a name, or select **Use the key in …** in the account form. Eva saves the name of the variable and reads the key each time it needs it. Each name works only with its own service. The other fields and the choice of a default work as usual.

The variable must stay set where Eva runs. If it is gone, the account moves to **Needs sign-in** and says which name is missing. A background service may not see the variables from your terminal. You can also put the line `NAME=value` in `secrets.env` in Eva's data folder. Restart Eva after you change a variable.

### Sign in to OpenRouter without handling a key

Set the account name, model, effort and default first. **Sign in with OpenRouter** opens a review. **Cancel** returns to those choices and clears private inputs. Eva ignores any key file during browser sign-in.

- On a local computer, keep Eva open and select **This browser → Continue to OpenRouter**. Approve the request in the new tab. The original tab saves the account and reports whether it worked. This option needs the built-in app at `localhost` or `127.0.0.1` and two tabs in the same browser profile.
- For a server, another device or a browser that blocks tab communication, choose **Paste a code** when offered. Approve on the provider's page, paste the single-use code into Eva's **Authorization code** field and choose **Complete sign-in** within ten minutes.
- **Suggest $5 for one day** asks OpenRouter to prefill a $5 key limit and one-day expiry. Check both on the provider's page before approving. You can change them there. Eva cannot enforce them. Creating a key and buying credits are separate actions.

**Add an account → OpenRouter Free** is for a separate free-router account. It does not replace the default without your choice.

In the sample workspace, choose **Preview OpenRouter** and **Add example account** to try the same choices with an example name and a public model ID. For other API services, choose **Add example**. These settings live in preview memory only. The sample forms do not collect keys or connect to a provider.

### Find an OpenRouter model

In the OpenRouter form, choose **Browse models** and search by name or ID. This requests the public list without a key or a prompt. Check the context size, tool support and listed prices before you select a model. These are provider estimates. An individual request can have additional costs or restrictions.

You can also paste a model ID or an OpenRouter model page into the model field. For example, the format `https://openrouter.ai/demo/coder?reasoningEffort=max` selects `demo/coder` and sets effort to **Max**. Use an actual model your account supports. Keep the key in the separate key field. If the list is unavailable, you can still enter the ID.

## Import an OpenRouter key from this device

Choose **Choose .txt key file** instead of pasting. Select a plain text file up to 8 KiB containing just your OpenRouter key. Use **Clear file** to cancel. Eva reads it when you save, checks the format and sends only the key with the account settings. The original file stays on your device. Eva does not show the key or save it in browser storage. Only the provider can confirm that a key is active.

Use a trusted device and server. Import requires HTTPS when you access Eva remotely. HTTPS protects the transfer. It cannot protect a key on a compromised computer.

## Try one file

1. On the computer running Eva, make a clean project with a single text file named `example.txt`. Write a sentence in it. Use a sentence you can share with an external model.
2. Open **Models → Add an account → OpenRouter Free**. Give the account a name such as **Studio**.
3. Choose **Sign in with OpenRouter**, approve it on the provider's page and paste the one-time code into **Authorization code** within ten minutes. Alternatively, enter an OpenRouter API key in the key field. Keep both out of Chat.
4. Choose **Check**. This verifies the key. It doesn't send a prompt or guarantee that a free model is available.
5. In **Work → Start session**, choose that project, **OMP**, its default preset, **Studio** and **Ask for everything**. Leave Advisor off. Enter `Read example.txt and quote the first sentence.` Review the settings and start.
6. Compare the reply with the sentence you wrote. The read can run without a prompt. To try approvals, ask OMP to copy the sentence into a new file. Review the path and proposed change, then choose **Allow once** or **Deny**.

In **Chat**, you can send directly with Eva Native, OMP or Pi. For a Work-only choice, **Review in Work** brings your draft to the launcher. Only starting that session sends it. Existing Chat history stays in Chat. Use plain messages in a connected session. For an agent's own slash commands, choose **Agent default** in a new session.

## What runs where

![An example Work session with OMP, the Default preset and the Studio account](images/work-connection.png)

| Choice | What to expect |
| --- | --- |
| Agent default | Your usual agent, preset and sign-in on the computer running Eva. |
| Pi in Chat with a shared model | Select an API connection. Each turn starts in a temporary empty folder. Pi ignores project settings and has no built-in file or shell tools. Only tools you explicitly share with Pi in Plugins are eligible. |
| OMP in Chat | A private model profile with built-in tools disabled. Only plugin tools explicitly approved and shared with OMP Chat can be offered. |
| OMP in Work with a named connection | A separate profile with read, write and edit tools. You can also pick individual project tools at launch. OMP asks Eva about each tool. Eva applies the session's trust rules. Use the standalone program on Windows, with `omp.exe` on PATH or its full path in `WB_OMP_BIN`. |
| FreeHand with a named connection | A separate FreeHand profile. Its commands can run **without asking**. Available only on macOS, Linux or inside WSL when Eva runs there too, the computer is already on Turbo and the session uses **FreeHand’s own settings**. |
| Eva Native | Select a saved connection in Chat or a named model in Work. See [model order and tool behavior](work.md#presets). |

Install Pi on the computer running Eva. Eva looks for the `pi` executable on PATH or at the full path in `WB_PI_BIN`. On Windows use the standalone `pi.exe` or the [official Pi installer](https://pi.dev/) with Node.js in its default layout. Choose **Recheck** in Models after installation. On supported macOS and Linux hosts, **Add an account** also offers [ChatGPT with Pi](more-coding-agents.md#sign-in-with-pi) for Chat. This separate sign-in needs an explicit model and does not receive Eva plugin tools. Choose a different agent for projects that require a sandbox.

Named OMP and FreeHand sessions in Work require the default preset and Advisor off. A project that requires a sandbox keeps that requirement. Use **Agent default** if your settings are incompatible. OMP also checks for local environment and agent configuration files. Use a clean project for the example. Keep your original project's settings intact.

## What you share

A connected session sends prompts, relevant conversation history and tool results to the selected API. Review the project before granting file access. Eva stores the API key in the host's credential vault. Pi, OMP and FreeHand get a temporary local connection for that session. A keyless local connection needs no vault entry. A separate profile doesn't isolate files or commands from the operating system.

When you choose the free router, Eva asks [OpenRouter Free](https://openrouter.ai/docs/guides/routing/routers/free-models-router) for `openrouter/free` with zero prompt, completion and request price limits. The underlying free model can change between requests. A busy service, unsupported tool or rate limit can stop a turn. Eva won't try another account or a paid fallback. Check [OpenRouter's sign-in guide](https://openrouter.ai/docs/guides/overview/auth/oauth) for the provider's authorization steps.

## Manage a connection

- **Saved** means the account is configured. Listing accounts leaves the system vault closed. Choose **Check** to verify an OpenRouter key or check saved settings for a compatible server. Send a short message to test that server. If the vault is locked, unlock it and check again.
- Older versions of Eva cannot honor a named connection. Before downgrading, finish connected sessions and back up your data. Use a matching version of Eva to resume them.
- **Sign in again** updates the same named connection. It reads **Sign in** when the account is in **Needs sign-in**. Review which account you are authorizing, then resume the original session. Eva checks the connection and verifies the conversation before sending new input.
- **Change the key** puts a new API key in the place of the saved one. The models and chats of the account stay. Eva then asks the service for its models once and says when it refuses the new key. When a service refuses the saved key, the row of the account says so.
- **Remove** forgets a managed connection in Eva. It doesn't delete conversations or revoke the provider's key. A new account with the same name has a different identity.
- **Edit models** switches a model off or removes one that you added by its ID. The other models of the account stay available.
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
