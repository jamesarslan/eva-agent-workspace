# Chat with Eva from Telegram or WhatsApp Business

In **Settings → Messaging**, choose **Practice commands**. Follow the prompts to pick Scout, select Orbit, start a chat, return to an earlier one and stop a reply. This example runs in your browser. It sends no messages and needs no accounts, tokens or projects. The web preview shows two sample connections and cannot save changes.

## Before connecting

Sign in as the owner of the computer running Eva. In **Models**, check that the assistant you want to use has a working default account. Paired chats support Eva Native or Classic with a text-only model, OMP and Pi. Other command-line agents cannot answer through a paired chat. OMP or Pi may require local setup or a vendor sign-in on that computer. Keep Eva running to receive messages.

Each connection pairs with one person and has its own private text chats. Messages go through your messaging provider and can use model credits. The selected assistant uses its account defaults in **Plan** mode. A connection cannot read your other chat history, call plugins, approve actions, run commands or open a remote shell. Send plain text. Attachments and video are unsupported.

**Allowed projects** starts with no folders. Select only the projects you want available to this connection, up to 32. Eva lists visible projects with folders that exist and are outside a sandbox.

Use **Edit projects** on the connection to add or remove folders. Saving a change stops that connection’s current reply. A request already with the model may finish. Send `/projects` to check which folders are available. If the current one is no longer available, choose a different project or use `/project none`.

You can read paired chats in Eva. If you send a follow-up from the desktop, your next phone message will prompt you to use `/new`. Desktop follow-ups stay out of the conversation on your phone.

When you select a project, Eva can give the model the project name, a count of the files sampled and up to six programming languages with their file counts. The local scan is limited to 1,500 files and two seconds. Full paths, file contents and Git remotes stay out of this summary. Text you type into the chat is still sent, so leave out sensitive details. With an Eva-managed API account, Eva sends the planning instructions, recent paired conversation and this summary. When OMP or Pi uses its own sign-in, its client may also include the temporary working directory in the model request.

## Check progress from your phone

After pairing, open **Settings → Messaging → Edit projects**. Select the projects, check **Share Work and Factory counts**, then save. This is off by default. In your private chat choose a project with `/project Orbit`, then send `/watch`. If you linked an existing Telegram bot, send `/chat /watch`.

Eva returns running, waiting and ready Work counts and the status and verified task count of the active or most recent list in that exact folder since Eva started. Each command checks current access. There are no task names, paths, files or messages in the response. The command never calls a model, starts a run or approves a change. Removing all projects also turns off progress sharing.

## Pair Telegram

1. In Telegram, send `/newbot` to **@BotFather** and follow [Telegram’s bot setup instructions](https://core.telegram.org/bots/tutorial#obtain-your-bot-token). Use a dedicated bot. Another service using the same bot can interfere with delivery.
2. In Eva, choose **Telegram → Add bot**. Enter a connection name and the bot token. Review **Allowed projects**, confirm that you control the bot and choose **Create pairing link**.
3. Choose **Open Telegram** and tap **Start** in the private bot chat. Keep the [pairing link](https://core.telegram.org/bots/features#deep-linking) private.
4. Return to Eva. Verify the requesting Telegram user ID belongs to you before selecting **Approve ID**. Complete pairing within ten minutes. If you do not recognize the ID or the request expires, disconnect and start again.

### Already using Eva’s Telegram bot?

Choose **Settings → Messaging → Use existing bot**. Check the bot name and your private Telegram ID. Select the projects you want and choose **Link project chats**. Eva can offer this when the configured owner has a private chat ID on the bot’s allowlist. It keeps the original token and uses the existing listener.

In the private chat, try these messages one at a time. Substitute a name from each list.

```text
/agents
/agent scout
/projects
/project Orbit
/chat Which languages does this project use?
/chat /status
```

With a shared bot, use `/chat` before each question. Send `/chat /help` for the project shortcuts or `/chat /stop` to interrupt the reply. Ordinary messages and the original `/help`, `/status` and `/stop` still go to the original assistant. Choose **Unlink chats → Unlink now** to remove project access and keep the original bot running.

## Connect WhatsApp Business

This route requires a Meta app, a WhatsApp Business phone number and a public HTTPS callback. If you do not have a webhook endpoint, the Telegram route above works without one.

1. Choose **WhatsApp Business → Add number**. Enter the phone number **ID** from Meta and your own WhatsApp number, including the country code. Your own number is the only sender allowed for this connection.
2. Enter the access token and app secret. Choose a separate webhook verify token with 24–128 letters, digits, underscores or hyphens. Keep it for the next step. Review project access, confirm ownership and choose **Connect WhatsApp**.
3. Expand **Webhook setup**. Configure your HTTPS endpoint to forward only the exact callback path shown there to the local webhook receiver. Keep the Eva dashboard, other paths and API private.
4. In Meta, set the public HTTPS callback address and use the same verify token. Subscribe to the `messages` event. Follow [Meta’s webhook setup guide](https://developers.facebook.com/docs/graph-api/webhooks/getting-started) for verification.
5. From the selected number, send `/help` to the Business account. Return to Eva and choose **Refresh**. The account can stay in **Checking** until it receives a signed message from that number.

Enter credentials only in the designated private fields. Eva clears them from the form when you submit or leave Messaging. Re-enter private fields after a failed submission. Never paste secrets into a chat or a connection name.

## Commands in a paired chat

A dedicated bot accepts questions as ordinary text. If you linked your existing bot, use the [shared bot commands](#already-using-evas-telegram-bot) above. Shortcuts stay local to the paired account. Use `/workspaces` and `/workspace Orbit` as aliases for `/projects` and `/project Orbit`.

| Send | Result |
| --- | --- |
| `/agents` and `/agent scout` | List assistants and start a chat with one of them. Use an assistant from your own list. |
| `/projects` and `/project Orbit` | List allowed projects and start a chat in one by name. |
| `/project none` | Start a chat without a project. |
| `/new` | Start another empty chat with the current assistant and project. |
| `/watch` | See Work and Factory counts for the selected project if you enabled sharing. Use `/chat /watch` with an existing bot. |
| `/where` | Check the current assistant, project and chat. |
| `/chats` and `/switch 1` | List up to 12 recent chats for this connection and return to chat #1. The newest appears first. Chat numbers stay the same. |
| `/stop` | Ask Eva to cancel only the reply in progress. Other sessions continue. |
| `/help` and `/status` | See available commands or check the connection. |

Choose **Disconnect** next to one account and confirm with **Disconnect now** to remove that connection. If a token might have been shared, revoke it with the provider too.
