# Choose the account for a message

If the coding agent on your computer already works, **Agent default** keeps its current setup. Use **Models → Agent sign-ins** to name a specific sign-in, keep two accounts separate or continue a conversation with another agent.

## Connect an agent

1. Install the agent on the computer running Eva. For a remote Eva host, this is the remote computer. On Windows, Eva needs the agent's `.exe` file. A `.cmd` wrapper alone won't work.
2. Open **Models → Agent sign-ins → Add profile**. Pick the agent and a short display name such as **Studio**.
3. Choose **Existing sign-in** to use an account already signed in there. Choose **New profile** to keep a second sign-in separate. Save it.
4. Choose **Check** for an existing sign-in, or **Sign in** for a new one. Finish in the provider's own app or page. Keep login codes and keys out of messages.

On a new installation with a checked account and no available native model, Chat asks **Who should answer?** Pick an account to select its agent too. Your draft stays in the composer until you send it. Only accounts allowed at the current safety level are offered there. You can still open the settings guide with `/settings`.

| Agent | Sign-in for a new profile | What to check |
| --- | --- | --- |
| Codex | Choose **Browser** on the Eva host or **Device code** from another device. Complete sign-in with ChatGPT. | Use a Codex installation with app-server support. Device sign-in depends on your account and workspace. |
| Claude Code | Run the command shown in Models in a terminal on the host. Sign in with Claude. | Use Claude Code 2.1.268 or newer so Eva can check the selected profile directory. |
| OMP | Run the command shown in Models on the host. Pick a provider in OMP. | Use a profile with one signed-in provider account. An existing OMP profile name is optional. Leave it empty to link the default. |
| FreeHand | Run the command in Models on the host. Sign in with ChatGPT. | Use macOS or Linux. On Windows run both programs in WSL. FreeHand can run commands without asking. Eva requires Turbo for this route. |

Eva runs the agent's own tool. A named profile selects that tool and its account. The provider controls plan eligibility, billing, model availability and limits. OMP uses its own profile settings. A successful check doesn't guarantee a particular model or remaining quota. Use a [saved API connection](model-connections.md) for Pi Chat. Eva Native and OMP can use these connections in Chat and Work.

## Choose a model and a default

In **Models → Agent sign-ins**, choose **Choose model** beside a checked Codex account. Eva asks the installed Codex app-server for the models it offers. Select one and save, or select **Codex default** to return control to Codex. The choice applies when Eva launches Codex for that profile in Chat and Work. Eva leaves your standalone Codex settings alone. Availability and plan limits can change.

**Make default** selects the sign-in for new chats and Work projects without a remembered choice. **Clear default** restores normal agent selection. This is separate from **Who answers** and the model order used by Eva’s own router. Changing the default does not move earlier messages or retry a request through a different subscription.

## Switch in Chat

Choose the agent and account below the draft. The choice applies when you send. It doesn't change your computer's default. To test, open a new chat, write `My example color is teal.` and wait for an answer. Switch accounts, ask `What color did I name?` and read the review.

- **Cancel** keeps the draft. **Share and send** lets the new agent read the earlier questions and replies in this chat. The provider can count that context toward usage. Classic uses the six most recent messages.
- **New chat** starts without the earlier conversation. Use it if the earlier text should stay with the original provider.
- If another tab changes the conversation, refresh and review it again. Eva refuses an oversized handoff instead of silently omitting messages. A named handoff can include up to 200 prior messages and 64 KiB of formatted text.

The account picker shows sign-ins and compatible API connections. Choosing a Work-only connection prepares a draft for review. Starting the Work session sends the draft. Earlier Chat messages stay in Chat. When you return, Chat keeps the sign-in you chose for that agent, even if you changed accounts in Work.

## Keep a Work session on one account

In **Work → Start session**, choose a project, its agent, the matching sign-in and the default preset. Leave Advisor off. A project that requires an OS sandbox keeps that requirement. Use **Agent default** there. With FreeHand, Work also requires **Experienced engineer**.

Eva checks a named profile again before use. If the sign-in changes, the account is missing or another terminal is updating it, Eva stops. Wait for sign-in to finish, then refresh **Models**. Restore the original account to resume existing work. To use a different account, review a new session and check the previous output before repeating a step.

**Remove** unlinks the profile from Eva. It keeps the agent's own files, sign-in and history. Reusing the label doesn't reconnect an old session. Finish active sessions first. Use the agent itself if you want to sign out.

[Terminal commands](commands.md#eva-accounts) · [API](api-newer.md#agent-sign-ins-and-chat-destinations)
