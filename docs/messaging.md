# Chat with Eva from Telegram or WhatsApp

Choose a [linked WhatsApp device](#use-a-linked-whatsapp-device) on a Unix host for personal conversations with photo questions and visual replies. Choose **Telegram** for a private bot that needs no public address, or **WhatsApp Business** if you have a Meta app and can provide a public HTTPS callback. The computer that answers your messages needs to be awake.

In **Settings → Messaging**, choose **Practice commands**. Follow the prompts to pick Scout, select Orbit, start a chat, return to an earlier one and stop a reply. This example runs in your browser. It sends no messages and needs no accounts, tokens or projects. The web preview shows two sample connections and cannot save changes.

## Before connecting

Sign in as the owner of the computer running Eva. In **Models**, check that the assistant you want to use has a working default account. Paired chats support Eva Native or Classic with a text-only model, OMP and Pi. Other command-line agents cannot answer through a paired chat. OMP or Pi may require local setup or a vendor sign-in on that computer. Keep Eva running to receive messages.

Each person gets separate chats. Messages go through your messaging provider and can use model credits. The selected assistant uses its account defaults in **Plan** mode. A phone chat cannot read your other chat history, call plugins, approve actions, run commands or open a remote shell. Telegram and WhatsApp Business use plain text. A linked WhatsApp device can also [reply with a picture or PDF](#get-a-chart-picture-or-pdf-in-a-reply).

For Telegram and WhatsApp Business, **Allowed projects** starts with no folders. Select only the projects you want available to this connection, up to 32. Eva lists visible projects with folders that exist and are outside a sandbox. Linked WhatsApp chats have no project access.

Use **Edit projects** on the connection to add or remove folders. Saving a change stops that connection’s current reply. A request already with the model may finish. Send `/projects` to check which folders are available. If the current one is no longer available, choose a different project or use `/project none`.

You can read paired chats in Eva. If you send a follow-up from the desktop, your next phone message will prompt you to use `/new`. Desktop follow-ups stay out of the conversation on your phone.

The answer of a [routine](routines.md#in-your-telegram-chat-as-well) comes to your Telegram chat only if you turn that on for this routine.

When you select a project, Eva can give the model the project name, a count of the files sampled and up to six programming languages with their file counts. The local scan is limited to 1,500 files and two seconds. Full paths, file contents and Git remotes stay out of this summary. Text you type into the chat is still sent, so leave out sensitive details. With an Eva-managed API account, Eva sends the planning instructions, recent paired conversation and this summary. When OMP or Pi uses its own sign-in, its client may also include the temporary working directory in the model request.

## Set up from the terminal

Open Eva on the computer that will receive the messages. In your own terminal on that computer, run `eva messaging` to see the connections and what to do next. Run setup in a private window. Enter secrets only when prompted. Eva hides them while you type.

Use the terminal’s Paste command for one value at a time, then press Enter. Press Ctrl+C to cancel. If your server requires a browser sign-in to verify the owner, use **Settings → Messaging** in the signed-in app.

- **Telegram** — Run `eva messaging telegram`. If you already have a compatible bot, Eva offers to link it. For a new bot, follow [Pair Telegram](#pair-telegram) to obtain the token. Open the link printed by Eva and press **Start**. Within ten minutes, run `eva messaging pair <id>` with the connection ID from the terminal. Check the Telegram user ID independently before retyping it. Disconnect if it belongs to someone else.
- **WhatsApp Business** — Run `eva messaging whatsapp`. Follow [Connect WhatsApp Business](#connect-whatsapp-business) to configure Meta. Use `eva messaging pair <id>` to see the callback path again while Eva waits for the first message. Keep the verify token private.

Run `eva messaging status` to check the result. A new connection starts with no project access. Run `eva messaging projects <id>` to choose projects and decide whether to share progress counts. Use `none` to clear project access. Run `eva messaging disconnect <id>` to remove the connection. Unlinking a bot you already used with Eva keeps its original listener.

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

## Use a linked WhatsApp device

On a Unix host you can use a dedicated WhatsApp number with a separate [Hermes WhatsApp bridge](https://github.com/NousResearch/hermes-agent/tree/main/scripts/whatsapp-bridge). This is an optional third-party linked device. It uses a QR code and needs no public webhook. Eva does not install the bridge or read the phone’s session files.

### Pair in Settings

Install the upstream bridge with its dependencies in the usual Hermes checkout under ~/.hermes/hermes-agent/scripts/whatsapp-bridge or in ~/.local/share/eva-whatsapp/bridge. The host needs Node and a bridge version with JSON pairing events and authenticated local requests. Leave EVA_LINKED_WHATSAPP unset. Use the local desktop or the signed-in [hosted Chat owner](hosting.md).

1. Open **Settings → Messaging → Link WhatsApp**. Enter the dedicated number and one to eight people with country codes. Give each a different short name.
2. Select **Show QR code**. On the dedicated phone open **Linked devices → Link a device**. Scan the private code in the original tab. If you linked a different phone, unlink it there before retrying.
3. Send /where from an allowed number. Use **Edit people** or run **eva messaging senders** in a terminal on the host. Saving restarts the connection. Each person has a separate chat. The dashboard owner can see these chats. Models see their text.

### Personal WhatsApp chats

People on the list start with Eva only. Each person has separate chats and notes. In **Edit people**, you can allow one number to list and switch to other bots. The terminal choices are **allow-bots** and **deny-bots**. Neither choice gives access to workspaces, commands, plugins, mail or dashboard approvals.

Before a number changes hands, remove it and save the list. Adding it back starts fresh: the phone cannot reopen earlier chats and its saved notes are cleared. Disconnecting the phone in Eva does this for everyone on the list. The dashboard owner can still read earlier conversations. Renaming a contact does not reset their chats.

- Send a normal question, or send one JPEG, PNG or WebP up to 8 MiB with an optional question as the caption. This needs the managed bridge and a Native model that accepts pictures. Eva uses a temporary copy and sends the picture to the selected model. The answer stays in this chat. A photo caption cannot run commands.
- Use **/remember I prefer short answers** or **Remember that I prefer short answers** to save a note. Use **/memory** to review, **/forget 1** to remove a note, or **/forget all** to clear the list. Up to 24 short notes follow this number across **/new** and go to its model. Eva hides notes that match a saved secret. You can still remove them by number. Clearing notes leaves earlier messages intact.
- Use **/new** for a fresh conversation, **/chats** to list conversations and **/switch 1** to return to the first one.

### Get a chart, picture or PDF in a reply

Ask a question in the linked WhatsApp chat. Eva can choose a visual when it makes the answer clearer, or you can request one directly. For example, try these messages in the same conversation.

1. “I studied 3 hours on Monday and 2 on Tuesday. Show my study hours as a chart.”
2. “Tuesday was 4 hours. Update the chart and the total.”
3. “Make a printable PDF with the corrected hours.”

For original artwork, [choose an image model](batteries.md#choose-an-ai-image-model) on the host and enable **Replies to allowed WhatsApp contacts**. Try “Create a photo of a tiny red lighthouse on a rocky coast at dusk.” The image provider receives the description. Each allowed contact can use the host’s shared daily allowance and incur charges. A read-only model cannot request a paid image. Changing the image settings stops an outstanding reply from using the new account or sending the old image. An attempt already with the provider can still count.

Eva can attach one [locally generated](batteries.md#make-a-chart-picture-or-pdf) PNG chart, schedule, simple illustration or PDF up to 8 MiB with a short caption. It goes only to the number that asked. Anyone on the list can receive these replies without **Can send ready PDFs** or an approval on the dashboard. The model supplies the content. It cannot open a saved file, choose another number or forward the result.

The chat keeps the caption and the data used to create the attachment so the model can use them for a correction. Eva removes the temporary file after the send attempt. If the bridge’s answer is missing or unclear, Eva marks delivery as uncertain and does not retry automatically. Check WhatsApp before asking again. An accepted send does not confirm delivery or reading on the phone.

### Send a PNG or PDF from Native Chat

In an owner’s Native Chat with file delivery, ask Eva to create or use a PNG or PDF and send it on WhatsApp. Name everyone in one request, such as “Make a picture of this schedule and send it on WhatsApp to Home and Family.” Review the file, caption and recipients on one approval card. **Allow everything** still leaves this decision to you. Eva will not request the same file for the same recipient twice in one reply. If delivery stops partway through, check WhatsApp before asking again. Sending once does not make the file available to phone users for later sends.

### Send a ready PDF directly from WhatsApp

In **Edit people**, turn on **Can send ready PDFs** for a trusted sender. The terminal command **eva messaging senders** offers **allow-pdf** and **deny-pdf**. This choice gives that number access to all current ready copies on this device. Someone who controls that phone can send them to any listed person without another approval. Leave it off for people who only need to chat or receive documents.

In Native Chat, ask Eva to prepare a PDF for WhatsApp under a short title, such as **Travel guide**. Review the file, title and senders once. Eva saves a private copy for seven days. The same title replaces a previous copy. Up to 24 copies of up to 20 MiB each can be ready. Expired copies are removed when the list is used again. Unlinking in Eva removes the copies.

From a trusted phone, send **/pdfs** to see ready titles. Try **Send travel guide to Family** or **Send travel guide to Home and Family**. A full number including the country code also works. For an explicit delivery command use `/send travel guide to Family`. A missing title or unknown recipient stops the command. The model cannot issue it, read the folder or choose recipients.

“Send me a chart to compare two days” goes to the model as a question. For an authorized sender with a matching ready title, “Send travel guide to me” uses the saved contact named **Me**. Use `/send` with the exact title and a listed name to avoid ambiguity.

To stop, choose **Disconnect phone** and unlink the device on the phone. The bridge keeps its own session directory.

### Use an independently managed bridge

1. Use a separate, private session folder. Run the bridge’s pairing command with `--pair-only --mode bot --session` followed by that folder. Scan the code from **Linked devices** on the dedicated phone. Keep the QR code, session folder and credentials private.
2. Run the same bridge with `--mode bot --session` and that folder, plus `--port` and an unused loopback port above 1023. Set `WHATSAPP_GROUP_POLICY=disabled`, `WHATSAPP_DM_POLICY=allowlist` and `WHATSAPP_ALLOWED_USERS` to a comma-separated list of sender numbers. Generate a fresh random `HERMES_WHATSAPP_BRIDGE_TOKEN` of at least 32 characters. Keep it in a private service configuration. Use a version that supports authenticated health, message and send requests with an authentication proof. Only Eva should poll this session.
3. Save a private JSON file outside projects and shared backups. Set permissions to `0600`. Use the same port and token, the dedicated number and one to eight distinct senders. Use digits with country codes, without plus signs. Replace all examples.

```json
{"port":18793,"token":"replace-with-a-private-random-value","number":"15550120000","allowed":["15550120001","15550120002"]}
```

4. Set `EVA_LINKED_WHATSAPP` on the Eva service to the absolute path of that file. Restart Eva with its usual owner authentication. Check **Settings → Messaging → WhatsApp · Linked device** and refresh. Send `/where` from each listed phone. The first message also checks that the linked number matches the configuration.

Each sender gets separate chats with Eva and can ask for pictures and PDFs. Visual replies need a bridge that supports authenticated `/send-media` requests and can read Eva’s private temporary file on the same host. Use the pairing flow in Settings for incoming photo questions, additional bots and prepared PDFs.

No project folders, commands on the computer, mailbox access or approvals are shared. The dashboard owner can read these chats. The selected model receives their text. The bridge can cache incoming attachments locally. Eva ignores them, group chats, outgoing echoes and senders without a matching phone identity. The bridge clears its queue when polled. An interruption can lose a message or reply. Check before resending.

To remove a sender, stop the bridge, update both lists and restart both services. Let Eva start with the number removed before adding it back, so it clears the phone’s notes and access to earlier chats. To disconnect, stop the bridge, unlink the device on the phone, remove the Eva environment setting and restart Eva.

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
