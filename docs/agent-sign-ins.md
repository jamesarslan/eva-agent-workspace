# Choose the account for a message

If the coding agent on your computer already works, **Agent default** keeps its current setup. Use **Models → Agent sign-ins** to name a specific sign-in, keep two accounts separate or continue a conversation with another agent.

**Why does my Codex account only appear under Codex?** That sign-in belongs to Codex. To use the same eligible ChatGPT plan in another agent, choose **OMP · Chat and Work** or **Pi · Chat only** in **Agent sign-ins** and sign in with that agent. Eva never transfers your Codex sign-in. Claude Code uses its own Claude account.

To choose one model across several agents, save an [API connection](model-connections.md) such as OpenRouter. Eva Native, OMP and Pi can use it in Chat. Eva Native and OMP can use it in Work, as can supported FreeHand installations in Turbo. API usage is billed separately.

## Connect an agent

1. Install the agent on the computer running Eva. For a remote Eva host, this is the remote computer. On Windows, Eva needs the agent's `.exe` file. A `.cmd` wrapper alone won't work.
2. Open **Models → Agent sign-ins → Add sign-in**. Pick the agent and a short display name such as **Studio**.
3. Choose **Existing sign-in** to use an account already signed in there. Choose **New profile** to keep a second sign-in separate. Pi always creates a new profile. Choose **Save profile**.
4. Choose **Check** for an existing sign-in, or **Sign in** for a new one. Finish in the provider's own app or page. Keep login codes and keys out of messages.

**Using `eva try`?** The [trial](setup-and-service.md) has its own temporary home. A regular terminal connects to your usual Eva installation. Use that installation for terminal sign-ins with OMP, Claude Code or FreeHand.

On a new installation with a checked account and no available native model, Chat asks **Who should answer?** Pick an account to select its agent too. Your draft stays in the composer until you send it. Only accounts allowed at the current safety level are offered there. You can still open the settings guide with `/settings`.

| Agent | Sign-in for a new profile | What to check |
| --- | --- | --- |
| Codex | Choose **Browser** on the Eva host or **Device code** from another device. Complete sign-in with ChatGPT. | Use a Codex installation with app-server support. [Device sign-in](https://developers.openai.com/codex/auth/) depends on your account and workspace. |
| Claude Code | Run the command shown in Models in a terminal on the host. [Sign in with Claude](https://code.claude.com/docs/en/authentication). | Use Claude Code 2.1.268 or newer so Eva can check the selected profile directory. |
| OMP | Run the command shown in Models on the host. For ChatGPT, choose OpenAI Codex in OMP. | Use a profile with one signed-in provider account. See [OMP and Vertex](#use-omp-with-chatgpt-or-vertex). |
| Pi | Use **Device code** to sign in with ChatGPT through Pi, then choose a model. | Requires Pi 1.10.0 on macOS or Linux. This profile works in Chat only, without tools. |
| FreeHand | Run the command in Models on the host. Sign in with ChatGPT. | Use macOS or Linux. On Windows run both programs in WSL. FreeHand can run commands without asking. Eva requires Turbo for this route. |

Eva runs the agent's own tool. A named profile selects that tool and its account. The provider controls plan eligibility, billing, model availability and limits. OMP uses its own profile settings. A successful check doesn't guarantee a particular model or remaining quota.

## Add a second account

Choose **Add sign-in** again, pick the same agent and choose **New profile**. For Pi, this is automatic. Give each sign-in a different display name across all agents, such as **Studio Codex** and **Studio OMP**. Check the account and workspace on the provider’s page before confirming. The display name is your label and cannot confirm which account you selected.

If the **display name is taken**, change it. If the **sign-in is already linked**, use its existing row, choose a different named OMP profile or select **New profile**. Changing the label alone cannot link a second account. Removing a profile keeps the agent’s sign-in and previous conversations.

## Use OMP with ChatGPT or Vertex

On macOS or Fedora, use OMP on the computer running Eva, under the same operating system account. If Eva runs on Fedora and you open it from a Mac, check the OMP setup on Fedora.

**For project work**, OMP Chat can use the conversation and [enabled folder notes](memory.md). Eva turns off OMP’s built-in file and shell tools in every Chat mode, including Build. For changes to local files, open [Work](work.md), check the folder and sign-in, and choose a trust mode before starting. **Strict** asks before each file change and command.

**For plugin tools in Chat**, use **Agent default** or a saved API connection and [share the exact tools](plugins.md#sharing-tools-with-omp-chat). A named OMP sign-in, Plan mode or a sandboxed project receives no Eva plugin tools in Chat.

**Already signed in to OMP?** Choose **Add sign-in → OMP → Existing sign-in**. Leave the profile field blank for OMP’s default profile. For a named profile, enter just its name, such as `studio` if you normally run `omp --profile studio`. To check [which settings folder OMP uses](https://github.com/can1357/oh-my-pi/blob/main/docs/settings.md), run `omp config path` or `omp --profile studio config path` on the Eva host.

Choose **Save profile → Check**. Eva shows **ChatGPT via OMP** when [OMP reports](https://github.com/can1357/oh-my-pi/blob/main/docs/cli-reference.md) one verifiable OpenAI Codex sign-in. Check older profiles again to see the label. OMP still chooses the model from its settings. For ChatGPT, make sure that profile uses an OpenAI Codex model.

**New OMP profile for ChatGPT?** Choose **Save profile → Sign in** and run the displayed command in a terminal on the Eva host. Choose OpenAI Codex in OMP, finish sign-in with ChatGPT, then choose **Check** in Eva. If the shortcut is hidden, use **Add sign-in → OMP → New profile**.

**Multiple sign-ins** means OMP reported several accounts. Choose a separate profile with one sign-in so Eva can check it before use. Your other profiles stay in place.

**Cannot verify** means OMP found a sign-in but gave Eva no usable account identifier. Choose a different profile or use OMP’s default account.

**No OAuth account** means OMP reported no OAuth sign-in in that profile. A working Vertex setup using [Google Cloud Application Default Credentials](https://cloud.google.com/docs/authentication/application-default-credentials) can show this result. These credentials are separate from the sign-in used by the `gcloud` command.

**Already using Vertex in OMP?** Keep your Google Cloud setup. In Chat or Work, choose **OMP → Agent default**. You can skip **Add sign-in** for this path. A named OMP sign-in checks for an OAuth account. It cannot verify Application Default Credentials (ADC).

1. Make sure the process that runs Eva has the same `GOOGLE_CLOUD_PROJECT` and `GOOGLE_CLOUD_LOCATION` as your working OMP session. A background service may have different settings from your terminal. See [OMP’s provider guide](https://github.com/can1357/oh-my-pi/blob/main/docs/providers.md).
2. In OMP, check the default role in `/models`. Choose an available model from `google-vertex`, for example `google-vertex/gemini-4-neon`. Check the other roles too if you want all work to stay with Google. OMP controls these choices and Google Cloud bills the requests.
3. To keep a separate default for new Work projects, save the roles in OMP with `/modelpreset save vertex`. Open **Models → Agents & Defaults → This computer**, select **vertex** under **OMP preset for Work** and choose **Save**. Choose **Follow OMP account default** to clear it. Existing project choices and Eva’s Chat account stay in place.

See [OMP’s model presets](https://github.com/can1357/oh-my-pi/blob/main/docs/models.md) for role and project overrides. To use the same Google Cloud project with Eva Native, [configure Vertex in Eva’s model order](models-and-lanes.md#gemini-on-google-vertex-ai).

## Sign in with Pi

1. Choose **Pi** under **Add sign-in**, give the profile a name and choose **Save profile**. Eva keeps it separate from any existing Pi or Codex sign-in.
2. Choose **Sign in → Device code**. Follow **Continue to OpenAI** and enter the code only on the OpenAI sign-in page. Confirm the account there. **Pi verifies the profile, not the signed-in person.**
3. After sign-in, choose **Choose model**, pick a model offered by the installed Pi tool and choose **Save**. You must select a model before using this profile. Choose **Pi** and the saved profile below your draft in Chat.

This sign-in uses [Pi’s OpenAI Codex connection](https://github.com/earendil-works/pi/blob/main/packages/coding-agent/docs/subscriptions.md#chatgpt-plan). It has no project file access, shell, plugins or Work sessions. Enabled [folder notes](memory.md) can still accompany your question. Choose another agent for projects that require a sandbox. To use a different account, add a separate profile. After a cancelled or expired sign-in, start a new device sign-in if the profile still needs one.

For Pi Chat with approved plugin tools, use a compatible [saved API connection](model-connections.md) and enable the tools for Pi. Any API charges are separate from your ChatGPT plan. Eva never switches a failed Pi request to another account.

## Choose a model and a default

In **Models → Agent sign-ins**, choose **Choose model** beside a checked Codex account. Eva asks the installed Codex app-server for the models it offers. Select one and save, or select **Codex default** to return control to Codex. The choice applies when Eva launches Codex for that profile in Chat and Work. Eva leaves your standalone Codex settings alone. Availability and plan limits can change.

**Make default** selects the sign-in for new chats and supported Work projects without a remembered choice. For Pi it applies only to new chats. It replaces the previous shared API default, local agent choices that followed it and the selected agent’s API default. Your saved connections, other agents’ separate defaults, OMP Work preset, remote hosts and saved project choices stay in place.

**Clear default** removes the preferred sign-in. To use an earlier API default again, select it in Models. Changing the default does not move earlier messages or retry a request through a different subscription.

## Switch in Chat

Choose the agent and account below the draft. The choice applies when you send. It doesn't change your computer's default. To test, open a new chat, write `My example color is teal.` and wait for an answer. Switch accounts, ask `What color did I name?` and read the review.

- **Cancel** keeps the draft. **Share and send** lets the new agent read the earlier questions and replies in this chat. The provider can count that context toward usage. Classic uses the six most recent messages.
- **New chat** starts without the earlier conversation. Use it if the earlier text should stay with the original provider. Review [enabled notes](memory.md) too, since those can be shared across chats.
- If another tab changes the conversation, refresh and review it again. Eva refuses an oversized handoff instead of silently omitting messages. A named handoff can include up to 200 prior messages and 64 KiB of formatted text.
- When you continue with the same command-line agent and saved account, Eva sends the most recent complete messages that fit those limits. A notice below the reply tells you when earlier messages were left out. If the last message alone is too large, no prior messages are sent. The full chat stays saved. Restate any older details that matter for your next question.

The account picker shows sign-ins and compatible API connections. Choosing a Work-only connection prepares a draft for review. Starting the Work session sends the draft. Earlier Chat messages stay in Chat. When you return, Chat keeps the sign-in you chose for that agent, even if you changed accounts in Work.

## Use Eva plugins in Codex and Claude Chat

1. In **Plugins**, open the account and approve the tools you need. Share each tool with **Codex** or **Claude** separately. Approving it for OMP or Pi leaves both off.
2. In **Chat**, choose Codex or Claude Code and its default sign-in or a checked named profile. Open **Plugins** beside the message box and select the account for this chat. Until you select an account, Eva sends no plugins to these two agents.
3. If Claude Code asks for permission, check the account, tool and arguments on the approval card. Approval covers one call. Declining, stopping the turn or letting the request expire prevents that call. Eva rechecks access after approval. During this turn, Eva declines requests to approve tools outside your selection.

The chat selection can only narrow saved permissions. An account linked to projects requires a chat in one of those folders. An unlinked account still needs both choices above. Wait for the turn to finish or stop it before moving the chat or removing its project. Revoking a grant blocks later calls. It cannot undo work already performed.

Turn plugins off for Plan mode and projects that require a sandbox. Safe mode, read-only or draft-only agents and read-only accounts can use only tools the server marks as read-only. Pick a tool with a name of 1–37 ASCII letters, digits, hyphens or underscores, with no double underscore. Custom servers and trigger-only connections aren't available here.

Eva supplies temporary MCP settings to the installed CLI. [Codex](https://developers.openai.com/codex/mcp/) keeps its own tools and policies. [Claude Code](https://code.claude.com/docs/en/cli-reference) uses only the supplied MCP servers for a selected turn. The CLI’s own permissions still apply. These choices do not edit the CLI’s saved settings or enable Work plugins. Use the native executable on Windows. The integration was checked with Codex CLI 0.171.0 and Claude Code 2.1.340 using a local test model.

## Keep a Work session on one account

In **Work → Start session**, choose a project, its agent, the matching sign-in and the default preset. Leave Advisor off. A project that requires an OS sandbox keeps that requirement. Use **Agent default** there. With FreeHand, Work also requires **Experienced engineer**.

An API account chosen for **FreeHand** in **Models → Agents & Defaults** applies to new Work projects. Chat keeps your FreeHand sign-in. To use a host connection in Work, select it in FreeHand first, then choose [FreeHand default and Agent default](work.md#presets).

Eva checks a named profile again before use. If the sign-in changes, the account is missing or another terminal is updating it, Eva stops. Wait for sign-in to finish, then refresh **Models**. Restore the original account to resume existing work. To use a different account, review a new session and check the previous output before repeating a step.

**Remove** unlinks the profile from Eva. It keeps the agent's own files, sign-in and history. Reusing the label doesn't reconnect an old session. Finish active sessions first. Use the agent itself if you want to sign out.

[Terminal commands](commands.md#eva-accounts) · [API](api-newer.md#agent-sign-ins-and-chat-destinations)
