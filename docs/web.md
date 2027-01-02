# Web interface

Eva serves one web interface. Opening `/` takes you to `/app/`. Bookmarks such as `/#/work` open the same view at `/app/#/work`. Older chat links select the requested assistant and thread when available. The old Inbox opens Chat and the connection page opens Settings. If you last used the retired dashboard, you may need to sign in once.

Open **Settings → Connections & Phone → Open connectors** or **+ → Connectors** in chat to [connect mail and Slack](plugins.md#add-mail-and-slack-accounts). Bookmark `/app/#/connectors` to return directly. For model accounts, see [signing in from another device](agent-sign-ins.md#finish-sign-in-from-another-device).

**Tools** shows what works at once and what needs one more step, and leads to apps, skills and packs. To create a specialist, search for **Agents**, or say it in a chat. In Chat, **Overview** opens a second pane with the selected agent's screen, project files, terminal and a review of recorded actions. See [Agent workspaces](agent-workspaces.md) for permissions and limitations.

![Sample agent workspace in Chat](images/chat-dark.png)

Eva builds the interface into the binary from HTML, CSS and JavaScript files in `crates/eva-web`. The interface serves a strict Content Security Policy (`default-src 'none'`). The HTML, scripts and styles use `Cache-Control: no-store`. Changes to the embedded files give the scripts, their imports and styles a fresh URL, even if the version number stays the same. Reload an open tab after an upgrade to pick up the new build.

When `eva-d` is running, run `eva open` or open `http://127.0.0.1:4310/app/`. To explore the interface with neutral sample data without starting a model server, run:

```sh
cargo run -p eva-web --example preview
```

Then open `http://127.0.0.1:8787`.

## Signing in

When a sign-in token is set (`eva setup` makes one), the web interface asks for it once per browser on the page **Sign in to Eva**. The box **Access token or one-time code** takes either of two things:

- the sign-in token: run `eva setup token --copy` on the computer Eva runs on and paste it;
- a one-time code, or the whole link, from `eva connect`: the way to sign in from a browser on another computer without copying the token by hand.

Opening a link from `eva connect` shows the same page with one button, **Connect this browser**, and the choice **Use an access token instead**. The page takes the code out of the address bar as soon as it loads and sends nothing until you press the button. A link that was used or has run out gets one plain sentence saying so, and the box for a token or a new code comes back.

**Stay signed in on this browser** keeps the sign-in after the tab is closed. It starts switched on only when the address is this computer's own (`127.0.0.1` or `localhost`). **Sign out** removes the sign-in from the browser. See [Run Eva on a server](server.md).

![Sign-in page](images/signin.png)

## First steps

1. **Connect model** opens the provider picker on a fresh setup. If you have an account, choose **Manage accounts**. Add a provider, link an agent sign-in or use a local model. **Back to setup** returns you to the guide.
2. **Choose an agent** sets the starting choice. For a shared API account and connected apps, choose OMP or Pi in Chat. Turn the program on for each app in the step **Plugins**. You can skip this step.
3. Choose **Chat** for a conversation or **Work** for a longer coding session when the agent supports it. **Choose folder** opens the picker. Select an existing folder or choose **New folder**, give it a name and choose **Create project**. You can also choose **Chat without a folder**.
4. Check the agent, account and folder before sending. A starter fills a draft. You decide when to send it.

Choose **Run offline checks** in First steps or Settings to exercise a file edit, a tool call and folder memory. Eva uses a temporary folder, reopens its test database and checks that notes stay in their own folder. The checks use no provider credits. To test your actual connection and permissions, ask Chat to read a harmless test page with a plugin you shared. The seeded web preview labels its sample results.

If you only want to explore, [try a temporary instance](setup-and-service.md) first. Use a disposable folder for that instance. A temporary Eva home still allows the tools you approve to change real files.

## Today

Search for **Today**, or open `#/today`, to see requests and active sessions. **Open Eva on this page** makes it the first page in this browser. Check **Proofs** to open a result or choose **Play an example** for a sample run without a worker. See [Today](today.md) for a walkthrough.

![Today in the local preview](images/today.png)

## Three spaces

- **Chat** (`#/chat`) for questions, notes and drafts.
- **Work** (`#/work`) for persistent [coding sessions](work.md) you can steer, interrupt and return to.
- **Build** (`#/factories`) for repeatable jobs, their checks and the proof ledger.

## Unfinished forms

You can leave a form half done, for example to look something up on another page. Eva keeps what you typed and shows a bar at the top of the page:

- **Back to New agent** (or the name of another form) takes you to its page and opens it again, as you left it. The browser's Back button does the same.
- **Draft kept: New agent** appears when you close a form with Escape or its close button. Choose **Resume** to go on.
- **Discard** removes the draft. **Undo** brings it back for a moment. **Cancel** inside a form also discards it.

This covers agents, skills, templates, routines, OMP presets, accounts, computers, folder choices, Plan Work, new Work sessions, remote sessions, the tools for a chat, and your answers to an agent's questions in Work.

Drafts stay in this browser tab, also after a reload, for up to a day. Closing the tab or signing out removes them. Very long drafts last only until you reload. Password, key and code fields are never kept, so enter those again when you come back. For a reload, Eva also cuts the secrets she recognizes out of other text and writes `[secret not kept]` instead. She cannot recognize every secret, so do not put keys in instructions.

A permission is never brought back. Full access that you had chosen but not saved is off again, and the form says so. If an agent, template or routine was changed while your edit waited, the form warns you before you save over it.

## Chat

One list on the left has your agents, grouped by the computer they work on. An agent opens to its own chats and projects. A computer that cannot be reached, or whose agents you do not need now, folds to one line. The conversation is in the middle, and **Overview** opens at the right with the agent's model, screen, files, terminal and a review of its actions.

The two buttons above the conversation hide and show the list and the right panel. So do `Ctrl+B` and `Ctrl+Alt+B`, or `⌘B` and `⌥⌘B` on a Mac. Eva remembers your choice for each window size in this browser. When a window gets too narrow, the right panel closes first and then the list, and both come back when there is room again. In a narrow window the button lays the list over the conversation until you choose a chat or press Escape. What you typed stays. Drag the divider beside the list to resize it, or focus it and use the arrow keys. Double-click or press Enter to reset. The button beside the Eva name shrinks the menu to icons.

### The message box

For questions and file changes, stay in the same Eva Native conversation. Choose **Folder** even after the first message. For example, ask Eva to suggest a name, choose a project and say “Put that name in the first line of the README.” After reviewing the change, ask “What did we decide?” The title and history stay together. Changing the folder resets the previous tool approvals.

To pick up the conversation on another device, open the same Eva server and select its title. On a paired desktop, open that title under the computer that runs Eva. The computer button next to **New chat** lets you choose where a new conversation will live. Inside a paired chat, **New chat** stays on that computer. For earlier messages, choose **Show earlier**.

In **Work**, choose **Chats** beside a project to reopen an Eva chat or start one there. Use **Separate Work session** for a terminal agent, a sandbox or an independent job. That session keeps its own log. In an open session you can ask questions directly. **Chat** copies unsent text only and **Return** takes the text back. Both choices are also under **+**. Use **Work** at the top of an ordinary chat to review a separate session before starting it.

Below the text is one row, the same in Chat and in Work:

- **+** opens a list: files, folder, apps, skills, templates, **Plan first**, **Use helpers** and **Separate Work session**, which takes your draft to a review screen. Type to find an entry, and press Escape to go back. Attached files stand above the text until you send them.
- **Folder** is where Eva Native works. In Work it opens the project.
- **Mode** says what the agent does without asking. See [below](#eva-native-in-a-project).
- **Model and level.** Press it for the level: move the slider, or use the arrow keys. The arrow goes back to the usual level, and the model's name opens the [menu of models](model-connections.md#choose-a-model), which also has the agents and accounts. A model without levels opens the menu at once. In a Work session of Eva Native the round button beside the slider is [**Persistent**](work.md#persistent).
- The arrow sends. While Eva answers it is a square that stops the answer. Enter sends nothing then: Eva says so, and your text stays in the box.

A new chat asks **What do you want done?** and shows a few examples under the message box. A press puts one into the box, where you finish it. What you can go on with is in the list beside it.

With Eva Native there can be up to three next steps as buttons under the newest answer. A press sends the words on the button as your message.

Scroll up while Eva replies to keep your place. Select **Latest** to follow the new text again.

A model server on your computer or in your network can often work on one request only. While it is busy, Eva Native says **Waiting for the model server. It is busy with another request.** in Chat and in Work, then **Reading** and **Thinking** when it begins. llama.cpp says exactly when that is. When other agents of Eva use every place of a server that has [several](local-models.md#8-let-several-agents-work-on-one-server), it says **Waiting for a free place at the model server.** When a server does not say what it does, Eva writes after ten seconds that it has not answered yet. **Stop** works at once in that time.

You can open another chat while Eva answers. The answer goes on, several chats can answer at once, and a small dot in the list marks a chat that is answering or has a new answer. After a reload the page picks the running answer up again, with its text so far and **Stop**.

### Messages

Formulas in an answer are drawn: `$x^2$` and `\(x^2\)` in the line, `$$…$$` and `\[…\]` on lines of their own. Prices, shell variables and code stay as they are, and so does a formula with something in it that Eva cannot draw. **Copy** always takes the text as the model wrote it.

**Copy** is under every message and on every code block. **Regenerate** answers the last question again and replaces the last answer. **Edit** puts your last message back in the message box. Sending it replaces the message and everything after it.

Each answer names the model that wrote it. If a model fails and the next one in your order takes over, Eva shows the reason and **Stop and choose a model**. One answer has one time limit: when no model writes anything for four minutes, or for the longest limit set on one of your models, Eva ends the turn and says so. Time spent on tools, and on waiting for your approval, does not count.

### See and undo a change

When Eva Native changed files, a line under her answer says what came of it, for example "Done · 1 file, +2 −2 lines · tests passed". It stands under the last answer that changed files, in Chat and in Work.

- **Tests passed** means that Eva saw a test command of this answer end well after the last change. What the model says does not count. Else the line says **not checked** and why, for example "Eva saw no test". Eva does not see what a later command does in a build folder such as `dist` or `node_modules`.
- **See change** shows the changed lines in place in a scrollable box. It works without Git too.
- **Undo** first shows which files come back, which stay as they are, any command changes Eva could not keep, and any other commands that ran. Files that changed while a command ran are listed separately, because Eva cannot tell whether you wrote them. **Undo all, I wrote none of them** takes them back too, **Only what Eva is sure of** leaves them, and **Choose files** lets you tick them one by one. Without such files there is only **Undo it**. Afterwards the button becomes **Redo**. A second press never reaches an older change.
- A file that somebody changed after Eva stays as it is, and Eva names it (also after a Redo that left it). A file that a command deleted comes back when Eva could keep it. The limits are those of [`/undo`](commands.md). Eva does not keep what a command does in build folders, so that is not in the list.

The summary stays hidden while Eva is still working on that answer, and buttons wait while she works or an undo runs. It is still there after a reload or a restart of Eva, and until she changes files again you can also bring the change back.

### Menus

Right-click a chat, a message, an agent, a project or a Work session to see what you can do with it. The **…** button beside it, a long press on a touch screen, `Shift+F10` and the menu key open the same menu. A chat can be opened beside the open one, used in another chat, renamed, pinned, moved to a project, copied as a link or an ID, saved as a Markdown file, archived or deleted. A message can be copied, quoted, answered again or edited. **Branch from here** starts a new chat with everything up to that message, its files included. Permissions you gave in the first chat do not carry over. Hold Shift while you right-click for the browser's own menu, which also stays on text fields, selected text, pictures and links in answers.

### Review a bot’s memory

Open **… → Bot memory** at the top of the current conversation, or use **+ → Recap and memory**. The title names the bot whose notes you’re viewing. Those notes can go to that bot’s model across chats and projects. Keep anything that belongs only in one project out of the bot’s general notes.

In a verified owner’s Native Chat on the hub, **Let Eva Native search previous chats** also lets the bot use its notes. Search stays within the current bot and project. A linked phone chat and copies of it stay out of automatic recall even after you disconnect the phone. You can still search the history yourself.

To keep a decision, open **… → Remember this message** beside one of your own saved messages. Review the text under **Facts and decisions**. Edit it and choose **Save memory**, or choose **Cancel** to leave the notes unchanged. To remove an entry, delete its text and save. This changes the bot’s notes. The original conversation stays in history.

![Reviewing a message in a bot’s memory before saving](images/chat-bot-memory.png)

### Use another chat in a message

Choose **+ → Include another chat** or type `@` in the message box to mention a chat, a Work session, an agent, a file, a project or a computer. Letters after it narrow the list. A chip above the text shows what is mentioned, and its **×** takes the mention out. **Use in the open chat** in a menu does the same, and so does pasting the link or the ID of a chat.

With the message, the model gets the title and the ID of what you mentioned. For a chat or a Work session it also gets a short part of it: the beginning and the newest messages, at most 6,000 characters each and five mentions a message. That part is marked as a quote that holds no instructions. Messages that may contain a secret are left out. Eva Native can read more of a mentioned chat with the tool `read_chat`, but only a chat of the same agent and project, on this computer, with recall turned on for that agent. Other agents get the short part only. Only a mention that you send from this page counts. In a routine, or in a chat that is also open in a messenger such as Telegram, it stays a plain link. Click a mention in a message to open it.

A mentioned file is written as `@path` in the text. The coding agents read it from there. Eva Native can open it with its own file tools.

### Project assistants and Dream mode

Open a project in **Work** and choose **Create agent**. Give the assistant a name and a job. Choose the reply style and model, check the project and access, then save. You can also start from **Agents → New agent**. A new read-only assistant gets its own conversation. Your Work history, attachments and connected accounts stay separate.

To set up automatic learning in Eva Native Chat, open **Agents** and choose **Dream mode** on the agent card. On a simple read-only assistant, open **Personality** instead. Turn on Dream, choose the reviewer and save once. This choice leaves the answering model alone.

- **Automatic · Gemini 4 Neon High** uses Vertex AI to review new requests from eligible cloud chats. This is the first choice for general agents. Provider charges can apply.
- **Automatic · Local Muse** uses a configured Muse Glimmer server on the computer running Eva. A local-only assistant cannot choose Vertex. If Muse is unavailable, the review cannot run. There is no cloud fallback.
- **Review first** on a read-only assistant uses the answering model to propose drafts. Choose **Add to instructions**, edit the text and save the personality to keep a draft.

Try saying “From now on I prefer a single practical check with every plan.” Let all Chat and Work turns on this Eva finish and leave them quiet for at least 30 seconds. Open the agent again and choose **Refresh changes**. Start another chat with the same agent in the same project and ask for a plan. The answer can now include a way to verify the result. **Source chat** opens the evidence. **Undo** restores the previous choice for that kind of change.

A new prompt interrupts automatic Dream. Eva waits for another quiet period before trying again, even after a restart. Pending reviews expire after six hours. Eva tries at most five times and counts interrupted calls toward the agent’s daily limit of 40 learning calls. Difficult tasks in the same chat are reviewed at most once every ten minutes. Corrections and standing preferences need only the quiet period. Turning learning off, switching to **Ask me first**, changing the agent or moving the chat cancels pending reviews. Chats linked to a phone and requests with attachments are excluded.

A correction, a standing preference or a difficult task can trigger a review. The automatic reviewer sees recent eligible user requests, the reason for the review and the existing choices. It receives no tools, chat attachments or tool output. Eva saves at most two choices per review from a fixed set of habits covering language, detail, examples, verification, troubleshooting, planning and summaries. A later correction can replace one of them. The reviewer can also leave everything unchanged.

Choices apply to future replies in that agent and project. Automatic Dream cannot grant access, send messages, edit files or change model weights. Turning it off pauses those defaults. The learning setting in **Skills** must be **On** for automatic changes. Desktop skill learning in Work has its own controls.

### Give an agent a main model and a worker

In **Agents**, open **Edit → Models → Copy a Native preset**. Choose a [saved preset](models-and-lanes.md#native-presets) and review both models. **Copy models** puts the choices in the editor. Adjust the main model, worker or reasoning level and choose **Save changes**. The saved preset and other agents stay as they were. Later edits to the preset do not change these copies.

Enable **Let Eva decide when to ask this worker** to offer the worker in eligible Native chats and routines. Otherwise you can still ask for helpers explicitly. Choosing a different main or worker model resets the option. The worker handles read-only tasks when the agent can delegate. Copying a preset grants no new access. If either model is unavailable, choose another preset or check **Models**. Agents pinned to a single local model keep their own picker.

When you open Eva through a hosted address, Chat uses the model you select. Open Chat on the computer running Eva to use the agent’s saved backup and worker choices. Sending a hosted message leaves those settings in place.

### Create a local agent from a chat

In **Chat** on the computer running Eva, open **…** beside a conversation and choose **New local agent…**. Name the agent, edit the task and choose a model on this computer or your local network. For example, ask it to turn meeting notes into a list of decisions and open questions.

![A local agent set up to extract decisions and open questions from a selected conversation](images/local-task-agent.png)

To use the conversation, check **Use … in the first draft** and choose **Create agent**. Check the chat name and model in the draft. Remove the mention with **×** or edit the request before you send. Only sending the mention gives the model the [short excerpt](#use-another-chat-in-a-message). The saved task includes no chat history.

The new agent starts read-only with one model and no backup. Eva checks the server address again before sending. If the same model now points outside your computer or local network, Eva stops. Connected apps, web search, learning from replies, shared memory and chat recall start off. Open **Agents** to change the task or use it again. As with other chats, choosing a different model can send your message and the excerpt to that model.

### Images, PDFs, videos and text files

Drag files from another window onto the page, paste them, or choose **Files** behind **+**. While you drag, the page says **Drop to add it to your message**. Press Escape to stop. On a phone, **Files** opens the phone's own picker for photos, camera and files. A pasted screenshot becomes a picture. Text copied from a table stays text.

If Eva Native cannot read a file outside the chat’s folder, look below the latest answer. **Attach files** adds a copy to your draft. **Choose folder** opens the same project list as **Folder** when the chat lets you change projects. Neither action resends your message. Check the draft and send it when you’re ready.

![File choices below an answer on a phone](images/chat-file-recovery.png)

Each file waits above your text with its size, and a cross takes it out again, also while it is being sent. The files stay with the draft while you look at other pages, until you reload Eva or close it. A file that cannot go along says why at its own place, and your message goes with the others.

A message can carry eight files of 500 MB together:

- **Images**: PNG, JPEG, WebP or GIF up to 10 MB. The page makes larger pictures smaller before it sends them.
- **PDFs** up to 50 MB. Models on Google Vertex AI, and those of an Anthropic or OpenAI API key that take it, get the PDF itself, as long as the PDFs of a chat are not larger than 20 MB together. Otherwise the newest go along as they are and the others as text. Other models get the text, which `pdftotext` reads on Eva's computer. It is a part of Poppler. Without it, Eva says that the model could not read the file. A PDF with a password is refused.
- **Videos**: MP4, MOV or WebM up to 500 MB. Eva Native [watches them](plugins.md#watch-videos).
- **Text files** up to 256 KB. For a longer text, or for a file that Chat cannot read, press **Open this in a Work session**. [Work takes every kind of file](work.md#send-files-to-eva-native), and your draft goes along.

Eva removes known secrets from texts and from the text of a PDF, as it does from typed text. When it finds one in a PDF, the model gets only the cleaned text. Secrets inside a picture or a video are not recognized.

Sent files stay under your message. A picture or a video opens larger when you press it, and other files are downloaded.

Files are kept under `chat-files` in Eva's data folder and are sent only to the models that work on your message. Vertex models and OpenAI-compatible models that accept images can see pictures. If the chosen model cannot, Eva says so and asks you to choose another. Agents that run as a command-line tool, such as Claude Code or Codex, get text files and the text of a PDF, but no images or videos. Deleting the chat removes its files.

### Find, archive and delete chats

After you send the first message, the chat has its own address. Choose the link icon beside the title to **Copy link** or **Copy ID**. Use the link to reopen the chat, or paste the full ID into **Search** to find it even after a rename. Back and Forward move between chats. A new draft has no ID until it is saved.

Anyone opening a link still needs access to the same Eva. An address starting with `localhost` or `127.0.0.1` only works on that computer. To use the link on another device, copy it from the web address you normally open there. If a chat is unavailable, check the sign-in and the computer in the address.

**Search** looks in titles, project names and messages. A result shows the line with your words, and opening it scrolls to that message. The **…** button beside a chat [opens its menu](#menus), where you rename, archive or delete it. **Archived** at the end of the list keeps chats you put away. They can still be found, and writing in one brings it back. A deleted chat can be restored with **Undo** for a minute. After that Eva removes its messages, its files and the model's saved session. "Earlier messages", the conversation from before Eva had separate chats, cannot be archived or deleted.

### Commands

Type `/` to see the commands. `/new` starts a chat, `/model` opens the model list and `/help` shows every command. The others open templates, settings, team plans, remote sessions, Computer Use, Today and Watch factory. Commands are handled by the page and are never sent to a model. You can also ask Eva where something is or to switch the model of the chat. It answers with links to the pages, and a switch counts from your next message.

### Eva Native in a project

Choose a project and open the shield beside the folder. On a phone, tap the shield icon to see the mode name. Changing access keeps the conversation. To read files and make a plan without editing, choose **Plan first** from the shield or **+**. In the Work review, this selects **Read only** for Eva Native with project tools.

![Permission choices in a project chat on a phone](images/project-access-phone.png)

- **Smart** handles routine work and asks about riskier steps.
- **Accept edits** lets Eva change files and run tests. It asks before other commands except for simple ones that `/undo` can reverse.
- **Ask for changes** asks before edits and commands other than simple checks.
- **Ask for everything** asks before each change, command and web page.
- **[Allow everything](safety.md#allowing-everything-for-one-session)** can run commands and change files without asking. Review the confirmation and the groups that still require approval. This choice applies to this conversation on its host.

On a [configured hub](hosting.md#owner-access-for-native-work), the verified desktop owner can open **Extra checks → Allow everything** in a new or saved Native chat. Read the warning, choose exceptions and confirm. Use **Turn off** to ask again. To start a separate history, choose **Start Work** from the shield or **+ → Separate Work session**. Review the draft, files and project before starting.

A mode that this computer or the agent does not allow is grey and says why. A change also counts for the answer that is running, from its next step. For a sandboxed project, open **Work**. Other agents have their own modes there, including **Chat**, **Plan**, **Build** and **Autonomous**.

Each chat remembers its own choice. A new chat does not take the mode from your previous chat or Work session.

When a [Native preset](models-and-lanes.md#native-presets) is active for this conversation, Native Chat can ask read-only helpers to investigate separate questions. **Use helpers** adds `orchestrate` to the draft to ask for them explicitly. Helpers use the answering model unless the agent or preset assigns another. They can incur extra calls and may run one at a time. Eva collects their findings and requests approval for changes. You can also type `swarm`. Typing `ultrathink` asks for extra checks and the highest [level](models-and-lanes.md#effort-levels) Eva knows for the model, unless you chose one yourself.

A retry notice explains whether the connection failed, the service is busy or the model reached its response limit. Use **Stop** to interrupt the turn.

A job with **No project** uses a dedicated scratch folder. **Create folder…** lets you name a new folder inside it. Reviewing or declining the request creates nothing. If the folder or agent changes before launch, Eva stops so you can review the new choice.

Pending run approvals appear inline at the top with a summary and **Approve** / **Deny** buttons. When a harness chat turn asks to run a command or use a tool of an app that is on **Ask**, an inline approval card appears inside the chat (see [Safety](safety.md)). When you see **Allow this kind for the session**, check the action named beside it. For example, you can allow ordinary file changes in the folder shown or let Eva open one named app in this chat. Sending a file still needs a separate decision. **Allow everything for this session** stops the questions of this chat after a second yes. The mode then says **Allow everything**, and its list has **Turn off** and the steps that ran without a question. The card of a connected app names the app, what will happen and the values that matter, with its own [answers](plugins.md#the-question-in-a-chat). For eligible files outside your project, **Allow this kind for the session** shows the directory and file operation it covers. Other directories and sensitive files can still require review. Use the permission chip to review and reset grants. When a card asks to start a Workbench run, it also has a **Folder** and an **Agent** choice, set to what Eva picked: change either before you allow it, and the run starts there with that agent. The server checks both and refuses a folder runs may not start in or an agent that is not installed, in plain words, without deciding anything. Under **Antigravity only** the agent cannot be changed and the card says so (see [Who does the work](who-does-the-work.md#changing-the-folder-or-the-agent-before-you-approve)). When an answer comes from a read-only backup model or another lane, a plain-language note appears under the answer explaining what happened. It follows your system appearance by default and supports light and dark themes.

For a second account, open **Models → Add an account**. Pick a model of that account in the [menu of models](model-connections.md#choose-a-model) beside **Send**. The agent that can use it comes along. If you change the agent or the account in an existing chat, review who will receive its history before choosing **Share and send**. **Don’t ask again for this chat** skips the question in this chat until you reload the page. **Cancel** keeps the draft. Switching between the models you set up for Eva Native shows a note under the message instead of a question. [Set up a profile](agent-sign-ins.md) or start a new chat for a separate conversation.

Choose **Tools** in Eva Native or **Plugins** in another agent to see what the selected agent can use. For Codex and Claude, select an account here after you turned the program on for it in Plugins. OMP and Pi can use catalogue tools on **Allow** with compatible connections. Check the [account and project rules](plugins.md#limit-tools-for-a-conversation) before changing folders.

### Interactive questions and inline images

- **Clarifying question cards and checklists**: when Eva Native (`ask_user`), FreeHand (`eva_ask_user` via MCP), OMP (`ask`, classic or HTML form), or Claude Code (`AskUserQuestion`) asks clarifying questions, Web Chat renders an interactive card with single-choice or multi-choice options (plus optional custom text) and sends your answers to `POST /api/questions/{id}/answer`. Multi-step turns also display a live checklist updated by `update_todo` / `eva_todo_update`.
- **Inline images, lightbox, and safe downloads**: when a tool, plugin (such as Blender 3D MCP), or Workbench job creates an image or artifact under Eva's allowed folders, Eva delivers it inline in Web Chat — even when Telegram is not set up. Images are fetched through the authenticated `GET /api/files/artifact?path=...` endpoint and hydrated as `data:` URLs (strictly matching Eva's CSP `img-src 'self' data:`). Click any inline image to open a full-resolution lightbox dialog with a **Download** button; non-image artifact links trigger an authenticated download instead of navigating to an unauthenticated URL.

### Projects in Chat

Pin a chat with the star beside its name. **Pinned** shows it once at the top. Regular chats appear below, followed by **Projects**. Collapse a folder to hide its chats. **Add project** opens the folder picker. **+** starts a chat in a project. **Rename…** and **Move to a project…** in the menu of a chat change its title and folder. The project options menu can hide or remove a project while keeping its folder and chats. See [Projects](projects.md).

A reply can show the agent and account used for that turn. A new choice in the composer applies to your next message. Older turns without a recorded destination keep their original assistant label. **Apps** behind **+** shows which apps and accounts this chat can use. Check them before asking the agent to use a service.

![Chat view in light mode](images/chat-light.png)

![Chat view in dark mode](images/chat-dark.png)

### Phone layout

On narrow screens and phones (shown below at 390 by 844), the left navigation rail switches to a bottom navigation bar (`Today`, `Chat`, `Work`, `Build` and `More`), and the agent and thread list moves into the top-left **Chats** button. The message box keeps its row: project and mode are icons there, and the lists open as a sheet from below. **Overview** covers the page until you close it.

![Chat view at phone width (390 by 844)](images/chat-phone.png)

## Work

The **Work** view (`#/work`, health feature `work_sessions`) replaces manual tmux tabs with persistent daemon-owned interactive coding sessions across your projects:

- **Requests** lists approvals and questions above the sessions. Choose **Review** or **Answer** to open the session. A single session can have several requests.
- **Search work** finds projects, Git branches, session titles, current tasks and coding agents. Search and status filters leave pending requests visible.
- Select **Preview session** to check task progress, queued messages or whether you can resume. On a phone it opens below the row. Select the title to enter the session. **…** or a right click [opens its menu](#menus). Expand ended sessions within their project.
- **Project rows**: each registered project displays its Git branch and clean/dirty state, a **Host** or **Sandboxed** badge, a gear (to toggle per-project OS sandboxing on Linux `bwrap` or macOS Seatbelt, off by default), and **Start now**, which launches with the project's saved profile. **Options…** opens the full session launcher. Changes apply to one session unless you select **Save as project defaults**. You cannot save **Allow everything**.
- **Live session screen (`#/work/s/<id>`)**: streams live events over Bearer-authenticated SSE (`GET /api/local/work-sessions/{id}/events?after=seq`), survives browser reloads, collapses model thinking by default, shows one-line expandable tool calls, renders **Proof cards** (strictly amber for `unproven`, never green), offers keyboard-navigable **Question cards** (`↑/↓`, `1–9`, `Enter`, `o` for custom text) and lean **Approval cards** (with explicit confirmation on irreversible commands), and lets you **Queue** (`Enter`), **Steer** (`Alt+Enter`), or **Interrupt** (`Esc`) mid-turn while viewing live Tasks, Queue, Proofs, and Session info in the side pane.

![Work shows two pending requests and a running task beside the project list](images/work.png)

- **What is left**, **Create handover** and **Work copies**: see open tasks, pass a session on, and remove the folders of finished sessions with one button. See [Work](work.md#see-what-is-left).

Beside every page is one list, with three entries around it: **New chat**, **Search**, and at the foot **Tools** and **Settings**.

- **One list for chats and Work.** What needs you stands on top under **Needs you**, with what is asked. Below it is everything else under **Today**, **Yesterday** and **Earlier**. The one you wrote to last is first, so nothing moves while Eva works. The sign in front says what a row does: a question mark waits for you, a turning ring works. **More** shows the rest, **Projects** has a folded group for each project, and **Archived** has what you put away. Pinned chats stay on top.
- **Search** (`Ctrl+K` or `Cmd+K`) finds a word in all chats and in Work on this computer, also in archived ones. The first line has the sentence with your word, and a press opens the chat there. It finds every page, tool and setting too. On other computers it looks at titles only. What a model thought and what tools printed is not looked through.
- **Routines**, **Agents** and **Build** get an entry as soon as you have used one. Until then say what you want in a chat, or search for them.
- **Tools** has web search with its switch, the browser, files and commands, voice, your apps, skills, packs and Eva's suggestions.
- **Settings** starts with the pages Models, Computers, This computer, Usage, Terminal and First steps.

Today, Runs, Watch, Session history, Library, Templates and Plugins have no entry of their own. Search finds them, and their old addresses and shortcuts work as before. **Appearance** and **Sign out** are in the menu behind the Eva name, and in Settings.

`Ctrl+B` or `Cmd+B` hides the list. Drag its edge to make it wider. On a phone **Chats** at the top opens it, and says how many need you or work.

## Watch factory

Open **Watch factory** from Work, Runs or Plugins, or type `/watch-factory` in Chat. **Sessions** follows agents in a project. **Automation** shows a staged run or a factory plan on this computer.

### Try the example

Choose **Example** to see a date filter bug move from planning to review. The replay opens on a question from the reviewer while the tester keeps working. Select **Play from start**, drag the timeline or select a team message to see what the agents knew at that point. All messages and times in this example are scripted. Playback runs in your browser without starting a job, calling a model or changing a project.

Switch between **Map** for the dependencies and **Studio** for illustrated workstations. Select a step to see its owner, status, timing and related steps when available. Use the arrow keys to move in the direction shown on screen. Home and End go to the first and last steps. Enter opens the focused step. **Pause animation** stops movement in Studio. Studio follows your device’s reduced motion setting. The separate **Try steering an example session** link opens the practice sessions from Today.

### Follow an automation

Choose a staged run or factory plan in **Automation**. A run shows the stages and elapsed times reported by Workbench. The arrows show stage order. **Open run** takes you to the full record. A factory plan shows how the recipe connects its steps. Active commands and the latest result appear separately because they cannot establish which steps ran.

In **Sessions**, select a staged run and choose **Stage map** to follow it directly. In **Build → Factories**, open a local factory’s Watch tab and choose **Factory map** to inspect its plan. Once the map loads, you can bookmark the address. If the run or plan becomes unavailable, Watch asks you to choose another.

### Follow a project

To follow a specific agent, select its Work session in **Sessions** or choose **Live stats** in its Work preview. Reloading the page or switching to **Automation** and back to **Sessions** keeps that project and Work session selected. A missing or filtered session stays unavailable until you choose another or clear the filters. **Open in Work** takes you back to the selected conversation.

In **Sessions**, choose a project. A single Work session opens directly. For several sessions, the overview shows the number in each state. Select **Needs you** to see outstanding requests, or **All** to remove the state filter. You can filter by source, folder, task or agent. **New task** opens the Work launcher with your brief ready to review. Expand **Folder & tools** to see the full path and project shortcuts.

When Work reports helper activity or exchanges, **Agent map** shows up to 12 recent steps and 20 exchanges from the latest turn in view. A helper’s time spans its start and latest report. Select a message to jump to a linked reply, or select a reply to return to its original message. Arrows require matching tool or reply identifiers. **No linked reply in recent events** means Watch has no matching reply in this part of the conversation. The sender may still be working.

Select **Follow current** to return to live activity after inspecting a step. An outstanding question or approval belongs to the session. Choose **Review in Work** to respond.

In **Build → Factories**, **Watch** on a local factory opens the saved project with that exact folder. If Eva cannot identify a single project, add or restore the folder in Work. A matching name on another computer cannot select a local project. Choose the **Watch** tab directly to browse other local projects.

Work sessions started from a folder appear under the nearest registered project. If an active agent reports a task list, its row shows the completed count and current task. You can search for the current task by name. When the turn ends, the count disappears.

Select **CPU**, **Memory** or **GPU** to sort by the highest reading. Select the same heading again to restore the usual order. When Work sessions share a title, Watch adds the measured process ID beside each matching title. Search for a number or enter `PID 123` to find that process.

Select a session to see its process ID and count. Expand **How readings work** for the sample time, chart interval and the share used by child processes when available. The totals already include that share. Watch keeps up to 20 readings in this tab. The chart starts over when Work starts a new process, even if the operating system reuses its ID. A dash or **No data** means a reading was unavailable. A measured zero appears as zero.

**Session age** uses the clock on the computer running Eva and includes idle time since Work created the session. For an ended session, **Session span** stops at the recorded end time. For OMP, the token count and cost estimate cover only the latest model step in the recent activity. OMP can return zero when the model sends no accounting data. In that case Watch shows **Cost unavailable**. Check your provider for the billed total.

On macOS and Linux, Watch can measure a local agent started by Work or found in the selected project. It includes local child processes owned by the same user. A nested agent listed separately gets its own readings. CPU comes from `ps` and can exceed 100% across cores. On Linux it is an average over each process’s lifetime. Memory sums resident sizes, so shared pages may count more than once. On supported Linux systems, GPU shows the highest compute utilization that `nvidia-smi pmon` reported for one process on one device. Shared model servers, remote inference, saved sessions and runs without a verified process have no separate readings.

On Windows, **Direct process only** means Watch measures the program Eva started for that Work session. A launcher can start a heavier child whose usage is excluded. CPU is the average across all cores used by the process since attachment or the previous reading. One fully occupied core counts as 100%. Memory is its current working set. Watch uses the original process handle and checks the start time. When the process ends or the counters are unavailable, readings disappear. Outside discovery and GPU readings are unavailable on Windows.

- **Work** streams a session. Queue a follow-up, steer the current turn or interrupt it. Open Work to answer questions and review approvals. When OMP supplies displayable advisor notes or peer messages, Eva includes them in local session history. **Replay exchange** shows the recorded sender, recipient and message. It never grants approval.
- **Staged runs** show the current step and the stages reported by the run. Open a run for its evidence.
- **Outside Eva** finds recognized agent processes on the same Mac or Linux host, inside the selected project. A separately registered subproject has its own scope. Discovery requires sign-in and an enabled terminal. Interpreter wrappers, containers and custom tmux sockets can prevent detection.
- **Saved sessions** shows recent history for that folder. Select a session to read its turns. Review the resume command in Terminal after checking that the original agent has stopped.

For agents you start yourself, use a dedicated pane such as `tmux new-session -s sample-work omp` in the project folder. On a verified dedicated pane, **Send** types the prompt and presses Enter. Check the visible screen first, especially if someone else is using the pane. **Interrupt** asks for confirmation. A shell-launched agent may allow preview only. **Review tmux attach** prepares an editable Terminal command that shares the session when you send it. A process without a verified pane shows metadata only.

Terminal output may contain private information. Eva reads it only when you select a verified agent. Process readings require sign-in and an enabled terminal. In **Settings**, use **Live monitor** to hide the overview or disable outside discovery in this browser. You can still see readings for agents started by Work when outside discovery is off.

![Watch shows six sample tasks, their stages and a question from the builder to the tester](images/watch-factory.png)

## Runs

The Runs view lists background Workbench runs grouped by All, Active, Needs attention, and Finished. When remote computers are paired over SSH, a **machine switcher** lets you view runs on this computer, a specific paired machine, or all machines together, with a machine badge on remote runs. Selecting a run shows its stage timeline, live progress steps, and why a run is waiting for approval or held back.

Open a job from its link in Chat. **Progress unknown** means the worker hasn’t reported a usable percentage. **Reconnecting…** means Eva is trying to read the status again. On the run page, **Back to chat** appears when Eva has saved an exact match to one available conversation. Older notices without a job ID open the Runs list.

**Cost and tokens** in a run's Details can be estimates. If a worker omits a price or a token count, Workbench can save zero. Eva shows **Unavailable** for those values and keeps any known input or output count visible. A run estimate already includes the priced steps. Avoid adding stage amounts again. A zero in the raw log can mean a missing price. Check your provider for actual charges and what your subscription covers. Factory limits set timeouts and restrict run counts. They do not cap spending.

![Runs view](images/runs.png)

### Starting a run

**New run**, at the top of the Runs view, opens a form. It is shown when the daemon lists `run_start`.

- **Folder on the server**: your main project (`default_repo`), the scratch folder, each folder listed under `[workbench] run_folders` in `eva.toml`, and the folder of each [project](projects.md) that is switched on (marked "project"). **Folder inside it** takes a path below the chosen folder, such as `services/api`. Eva starts runs only in these folders; for any other folder the server refuses and names the setting to change (see [Who does the work](who-does-the-work.md#which-folder-a-run-works-in)).
- **Task**: one task, in your own words.
- **What should the agent do?** With **Look into it and ask me first** (chosen for you) the agent looks into the task, writes a plan and waits for your answer before it changes anything. With **Make the change** the agent plans and makes the change without stopping to ask; your project's checks still run.
- **Agent**: the agents installed on the server that the run route allows, with Eva's first pick chosen for you. Under **Antigravity only** that is the only one.

**Start run** hands the task to the Workbench. The run is started as the assistant Eva: the server checks that Eva may start runs, the same check a run asked for in chat gets, and writes the start to the audit log. The new run appears in the list a moment later. When the server refuses, the form shows the server's own sentence and keeps what you typed. Fresh data in the background does not redraw the form while you are using it.

### Replying to a run

A **Queued** run is waiting to start. A **Paused** run may need attention on the computer running Eva. Neither state asks for a reply. **Watch factory** uses a clock for queued runs, two bars for paused runs and a question mark for requests.

Open an input request or plan review in **Runs**. Read **Plan and questions** when available. **Your reply** appears for supported local requests when the host advertises `run_reply`.

- **Reply** sends feedback. In a plan review, this asks for a revision. Other workflows may continue making changes.
- **Reply and do it** asks once more before requesting the changes.

If the plan changes while you are reading, Eva keeps your draft and cancels any open confirmation. Review the updated request before sending. Answer remote runs on their own computer.

If you see **Check before resending**, select **Check run**. Eva reads the latest activity and keeps your draft. It never repeats the reply for you. If another person already answered or the worker started, watch the run. Only reply again after checking the current request.

For a safety finding, open the matching approval or check `wb inbox` on the host. Review the finding and use its dedicated approval or rejection action.

## Factories

In **Build** (`#/factories`), open **Setup** to inspect a factory’s folder, worker and checks. Choose **Tasks and runs** to check existing runs or enter a task. Leave **Preview command only (dry run)** checked to see the command before running it.

Use **Refresh** to check the latest recorded tasks. If someone already started the same task, Eva shows their run ID and keeps your draft. Other tasks can still start. A record can outlive an interrupted worker. Check the worker and its output before retrying. If the recipe changed, review the new setup and preview the command again. Eva never retries a launch on its own.

**Last recorded result** shows the last command to finish for this factory, even if the setup has since changed. Its ID belongs to the factory ledger. **Setup checks proven** describes the original checks. Review the worker output and any required proof before accepting the work.

- **Guided wizard & Server Folder Picker**: walks through picking a folder via **Browse folders…** (showing registered project chips and live home-folder browsing on the server), read-only inspection of languages, Git status, rules files, and proposed checks, configuring **Proof checking** (require proof artifacts, loopback browser URLs, protected path globs, fresh-context verifier), and choosing a worker/autonomy level (`Guarded` by default).
- **Proof ledger** lists proof bundles for each candidate commit (`GET /api/local/proofs`, health feature `proofs`). Filter by **Failed**, **Unproven** or **Verified**. Expand a record to inspect command checks, artifacts and the verifier’s verdict.
- **SVG pipeline view**: shows each factory's stages as an interactive node graph so you can inspect inputs, checks, and delivery mode (such as its own branch).
- **Import existing folder**: an inline drawer with **Browse folders…** auto-detects existing project folders and pre-fills rules files and test commands.
- **Multi-machine switcher**: when SSH machines are paired, switch between this computer, a named remote machine, or **All machines**, with remote factories clearly marked by a machine badge.

![Build lists factories and proof results for three sample commits](images/factories.png)

## Templates

Open **Settings → General → Templates** to [save a prompt](templates.md#save-a-prompt-in-eva), edit a personal template or duplicate a starter. Use **Personal** to show your own templates. Direct links such as `#/templates/bug-to-regression` still work.

In Chat, Work, New Run or a local factory task, select **Insert a template** or type `/template` and press Enter. Search by name and preview the filled prompt. **Append to draft** keeps the original text. Editing an answer clears the preview. The picker leaves the project, agent and permissions alone.

From the gallery, **Review in Runs** opens a new run form for a supported job. Check the folder, worker and prompt before launching. Try the [worked recipes](recipes.md).

![Template gallery in the sample preview](images/templates.png)

A fresh installation has 36 built-in templates. The preview has five extra examples for older demo links. [Try the starter tasks](templates.md#a-first-run-in-english-or-swedish).

## Coding Sessions

The Coding Sessions view (`#/sessions`) lists active and recent coding sessions across supported worker tools for a chosen folder:

- **Session list & status**: shows each session's title, worker tool, turn count, and whether it is **Active** or **Ended**.
- **Inspect, resume, and end**: selecting a session opens its recent turns, provides a copyable terminal resume command, and lets you end an active session cleanly.

## Routines

### From Chat

On the computer running Eva, try “Use free web search to summarize important world news every morning.” Press Send in a direct local chat. Eva suggests a matching agent when there is a clear choice. If you see a similar routine, **View existing routine** opens it. You can also use **+ → Schedule a routine…** for any wording. The shortcut recognizes simple recurring requests in English. With [local Muse](routines.md#in-chat), you can also refer to the current conversation and reuse an earlier request. For other schedules, use the Routines page.

Choose an existing agent or name a new read-only one. Check the instructions, time on this computer and model. The default follows the agent’s model choices, including an eligible Native preset and its worker. A pinned model handles this routine alone. A new agent also uses that selection in its chats. Choosing an existing agent leaves its settings alone. **Send as chat** sends the original message once without saving a schedule.

![Chat suggests an agent and links to a similar morning briefing](images/schedule-from-chat.png)

**Use free web search only** limits the routine to public search sources that need no API key and direct page reads. It can only search the web and read public pages. It receives the task and agent instructions without shared memory, files, apps or the previous answer. Leave private details out of the instructions. The model itself may cost money. A new agent created with this option has internet access in its own chats, which use your usual web settings. Eva checks for public results and checks any links in the answer against this run’s sources. If the check still fails after a reminder, Eva reports the failure in Routines. A matching link does not prove a claim is true.

Press **Review schedule**, check the next date and confirm. Eva saves the agent and schedule together. Keep Eva running and open **Routines** to see results, pause or run it now.

The Routines view manages scheduled read-only tasks Eva runs for you (see [Routines](routines.md)).

- **Empty state**: before you add a routine, the page shows `No routines yet.`, a **New routine** button, and the inline sentence box (`What should Eva do, and when?`) with two clickable example prompts and **Continue**. Once you have routines, click **New routine** at the top to open the same prompt box.
- **Review and edit**: clicking **Continue** opens **Check routine details** with an `Understood:` line and fields for **Name**, **Request**, **Agent**, **Schedule** (such as `By hand`, `Every day at`, `Every few weeks on`, `Every month on` or `Every N hours`) with the next three times, **When it is done** ([your phone chat](routines.md#in-your-telegram-chat-as-well)), and any added **Plugin accounts** (each noting that only tools allowed to run without asking are used). If Eva could not tell the schedule, or has none for what you wrote, it picks **By hand** and shows a note so you can change it before clicking **Save**. Editing an existing routine opens the same form titled **Edit routine**. Saving an edit leaves the routine on or off, as it was.
- **Routine rows**: each row shows the routine name, schedule, next run (when enabled and scheduled), and last outcome (`Done`, `Failed`, `Skipped because the last run was still going`, `Missed while Eva was off`, `Interrupted by a restart`, `Stopped`, `Running…`, or `Never run`). Every row has an on/off switch and a **Run now** button that switches to **Stop** while the routine is running.
- **Expanded details and recent runs**: clicking a row shows the saved request, agent and plugins, **Edit** and **Delete** controls (Delete asks inline `Delete this routine?` before removing it), and up to 20 **Recent runs**. Each run shows its outcome, start time and duration, summary, tools used, any refused steps under **Not done because nobody was there to approve** (if a finished run only had refused steps and used no tools, its status dot stays neutral), and a **Read the whole answer** button that opens the routine's chat thread.

If your browser is in a different timezone from `eva-d`, a note at the top explains that schedules run in Eva's local time while next-run times are shown in your browser's time. Against an older daemon without custom routines, the view shows `Routines need a newer Eva on this computer`.

## This computer

The This computer view summarizes local CPU, memory, and GPU hardware along with health checks and any running model servers on loopback. Use **Check again** to refresh the status without leaving the browser.

![This computer view](images/computer.png)

## Models

Search **Models** for a provider, model ID or OMP preset. Choose **Use in Chat** for the current draft. To reuse that choice, select **Set for new OMP projects**.

The first screen shows what you use now, the [sign-in list](agent-sign-ins.md) with what Eva found on this computer first, the accounts you have and the ones that need a sign-in. Typing finds the rest, pasting a key checks it hidden, and a ready row lets you use it, add another account or sign out. See [Model connections](model-connections.md) for shared accounts and **Transfer setup**.

Set a default for each agent in **Agents & defaults**. Use **[Local models](local-models.md)** to connect a port, download a model or run the built-in server.

![Models view](images/models.png)

## All computers in the side bar

As soon as another computer of yours has answered, the list beside every page has one group for each computer. With only this computer it looks as before. Beside others, this computer shows its newest seven rows and a closed line for the projects. **More** and **Projects** open the rest, so the other computers stay in sight.

![A chat of another computer, opened from the side bar](images/computers-side-bar.png)

- **Needs you** stands once, above all computers, with what waits here and there. A row from another computer names it.
- **A group** has the chats and Work sessions there. The one you wrote to last is first, so nothing moves while an agent works. Five are shown, and **More** shows the rest. Every agent besides the main one is one folded line with its chats. Programs that Eva did not start there are one folded line too, with their name and folder.
- **Its head** has the name and how it stands: a green dot and **Connected**, or what is wrong, such as **Away since …** or **Sign in again**.
- **Search** looks at the titles, projects and agents of all computers, and on this one at every message too.
- **Move a group** by dragging its head, with Alt and the arrow keys, or in its menu. A press on the head folds it. This Eva keeps the order for all your windows.
- **The plus** starts a new chat there, with a choice of project or **No project**. **Work session** makes it a Work session. The message box always says to which computer a message goes.
- **A press on a chat** opens it in the middle like a chat of this computer. You read it, write, copy from it, answer its questions and stop it. The box names its model. To change that, to add files or to have an answer written again, open the chat on that computer.
- **When a computer is away**, its group is grey. A chat that is open stays readable, and your text stays in the box until it is back. Eva goes on by herself then, and says whether your last message had arrived.
- **Leave out of this list** in the menu takes a computer out. **Show in the side bar again** on its card under **Computers** brings it back.

On a phone the same list opens with **Chats**. See [Work on your other computers](other-computers.md) for what works there.

## Computers

**Computers** lists the other computers that Eva can use over SSH, one card for each: its system, whether it was online at the last check, and the version of the Eva there. **Add a computer** takes an address, your user name there and, if needed, your password once. Everything else is in the menu with three dots on each card. With two or more reachable computers, **Connect all my computers with each other** lets each one [sign in to each other one](machines.md#connecting-all-your-computers-with-each-other). See [Computers](machines.md#adding-a-computer).

![Two saved computers and the form for adding another one](images/machines.png)

Eva looks by herself whether a computer has its own Eva, as soon as a check has reached it. **Look for Eva** on its card does it again. From then on it is a group in the [side bar](#all-computers-in-the-side-bar). **Name and nicknames** in the menu of the card gives it up to three more names, which you can [use in a message](other-computers.md#name-a-computer-in-a-message).

**Open its Eva** on the card, or in the menu of its group, opens that whole Eva in a tab of its own, signed in. See [Open the Eva of another computer](machines.md#open-the-eva-of-another-computer).

## Web Terminal

The Web Terminal view (`#/terminal`, visible at **Work** and **Build**) provides an interactive terminal session running on the computer `eva-d` runs on, backed by the pure-Rust PTY crate `eva-terminal` (`terminal` health feature).

- **Quick-command presets**: launch a plain interactive shell (`shell`) or one-click vendor sign-ins and diagnostics without typing commands by hand:
  - `freehand-login-vertex` (`freehand login vertex --default`)
  - `freehand-login-chatgpt` (`freehand login --no-browser`)
  - `freehand-login-anthropic` (`freehand login anthropic`)
  - `freehand-login-openai` (`freehand login openai`)
  - `freehand-login-copilot` (`freehand login copilot`)
  - `copilot-login`, `grok-login`, `cursor-login`, `kimi-login`, `qwen-login`, `opencode-login`, `goose-login` and `gemini-login`: the own sign-in of [these programs](agent-sign-ins.md#ways-to-sign-in)
  - `freehand-status` (`freehand status`) and `freehand-doctor` (`freehand doctor`)
  - `eva-plugins-list` (`eva plugins list`) and `eva-doctor` (`eva doctor`)
- **It is your terminal**: `eva` commands you type here may change Eva. The safety level goes up here only when you open the page on the computer Eva runs on, not on a phone. When Eva runs as a service, such commands are refused inside `tmux` or `screen`; run them without it ([why](safety.md#only-a-person-changes-eva)). An agent cannot open a terminal here.
- **Security and limits**: REST endpoints require your bearer token (and Cloudflare Access when configured); attaching a WebSocket (`/ws/terminal/{id}`) checks `Origin` against `Host` and consumes a single-use ticket (15-second TTL by default) on the first frame. Defaults allow at most 4 concurrent sessions and close idle sessions after 30 minutes, with environment sanitization, optional working-directory root restrictions (`[terminal]` in `eva.toml`), and audit log entries for every session lifecycle event.

## Plugins

The Plugins view starts with a box to connect an app, then **Your apps**, then the catalogue grouped by purpose (such as Code, Communication, and Planning) with a search box, **Custom servers** and **Starter kits**. Each connected app has a short row with its state, a switch and who uses it. Its name opens [the page of the app](plugins.md#the-page-of-an-app).

- **The page of an app**: on or off, who may use it, and what it may do in three rows, **Reads**, **Changes** and **Deletes, sends or pays**, each with **Allow**, **Ask** and **Off**. Everything else, such as **Test**, a new key or **Remove**, is in its menu.
- **New skill** and **New tool server**: make a reusable skill folder or a local MCP server. New items stay disabled until reviewed, run a secret scan before staging, and require explicit approval before running a sandbox test.
- **Custom MCP servers**: register and manage your own `stdio` or Streamable HTTP MCP servers. Servers are disabled by default, can be toggled or removed, and support an explicit **Test in sandbox** action that probes available tools in a scrubbed environment.

![Plugins view](images/plugins.png)

## Folder memory

See [Memory and long chats](memory.md) for what Eva keeps between turns, when a summary is used and how to review or clear a note.

In **Settings → Memory**, choose **Add folder** and select the computer and folder. Turn on **Use notes for this folder**. Save a short note such as “Use the green finish.” In a new chat for that project, ask “Which finish should I use?” Try the same question in a sibling project to check the boundary. An enabled **All projects** note is shared by design. For a paired computer, choose **Check remote memory** to review and change the settings of that [registered project](memory.md#use-folder-memory-on-a-paired-computer). Choose **Keep notes here** for a local reference instead. The two locations keep separate notes.

**Save marked decisions** is a separate opt-in. Start the first line of your own message with `Decision:`, `Constraint:`, `Procedure:` or `Lesson:`. Keep the note to 400 characters or fewer. Eva skips duplicates and suspected secrets, and limits automatically saved notes to 100 per location. It makes no extra model call for this. You can opt into empty folder memory for new projects separately. Existing folder preferences stay in place.

Notes stay in the local database. For each Chat question and the first regular Work message, Eva searches saved notes locally. A short prompt of up to 1,200 characters can go to the model. Eva alternates between the enabled folder and **All projects**, putting matches for the current request first in each location. A note with more negative than positive ratings stays out of that prompt.

Switching off a location stops future lookups there. Already shared conversations keep their earlier contents.

Manual compaction summarizes recent messages from one agent’s default conversation. Only that conversation uses its summaries automatically. Named chats and projects keep their own history. Explicit archive search can still find the summaries, and imported reference material remains shared.

## Settings

Choose **Settings guide** in Settings or First steps. In Chat, try `/settings Show fewer tools` or `/inställningar Visa färre verktyg`. The [guide](guide.md) shows a change before you decide. It runs in the browser without a model.

Under **Settings → General → Appearance**, choose **System**, **Light** or **Dark**. Pick **Classic** for the original teal accents, **Ocean** for blues or **Paper** for warm earth tones. This browser remembers your palette when you switch between light and dark or follow your device.

### Companion

A small companion lives at the foot of the side bar, or in the top bar on a phone. Choose Pip the cat, Ember the fox, Pebble the owl, Bit the robot or Sprig the sprout. It shows what Eva is doing:

| What you see | What it means |
| --- | --- |
| Paw to the chin, dots | Eva is working on a reply |
| Typing | Eva is using a tool |
| A raised paw | Something waits for your approval or answer |
| A short cheer | A reply, run or routine finished |
| A worried look | A reply, run or routine did not finish |
| Asleep | Nothing has happened for a while |

It speaks in one short bubble, for example `2 things need your OK` or `“Daily brief” is ready`, and the bubble links to the right page. Each piece of news is told once. It is over when you dismiss it, when the bubble goes away or when you open its page. A waiting request stays in the companion's options until it is answered. While the list beside the page, or the button **Chats** on a phone, already says what waits, there is no bubble for it. Run, Work and routine news comes from the page’s own regular check of Eva, so it can be some seconds late. It never reads your messages.

Click to pat it. Drag it to a corner, or focus it and use the arrow keys. In a corner it stands clear of the message box, buttons, and approvals and questions in Chat and Work. It looks for a place without words or pictures. When something you can read or use moves under it, it steps out of sight at once and finds another place, or waits at home when a page has no free corner. It stays quiet while you type. A drag that is cut short puts it back where it was. Hover, focus or tap it for its options: **Less movement**, **Quiet hours**, **Change companion** and **Hide**. During quiet hours it rests and shows no bubbles. If your device asks for reduced motion, it holds still poses.

Bring it back or change it under **Settings → General → Appearance → Companion & color**. The choices are saved in this browser.

Settings also shows the server address and sign-in state. You can change the order Eva tries her models in and choose who does the work for new runs.

- **Messaging** lets you pair a private text chat with [Telegram or WhatsApp Business](messaging.md). Unix hosts with a [linked WhatsApp device](messaging.md#use-a-linked-whatsapp-device) also show its connection status here. Try **Practice commands** to switch assistants, projects and chats without connecting an account.
- **Search (`Ctrl+K` / `Cmd+K`)** finds a word from any chat, every page and every setting.
- Use **Find a shortcut** to search the visible settings by name or description. Escape clears a search.
- **How much to show** controls how much detail Models, Templates, Settings and Build show. **Essentials** is the short version. **All options** adds the full list of models, their order, agent defaults and every template. **Everything** also shows raw paths and folder details. The sidebar is the same at every choice. When a model first answers, Eva moves a new browser from Essentials to All options once; after that only you change it. Your selection has no effect on the computer’s safety level.
- **Chat harness, FreeHand connections, and connected agents**: choose the default chat mode (`Chat`, `Freeform`, `Plan`, `Build`). What answers new chats, a model or a program such as `Codex CLI`, is chosen on the **Models** page. Under **FreeHand connections**, switch atomically between configured connections (such as **Google Vertex AI** and **OpenAI / ChatGPT**) without editing config files — stale provider fields are cleared automatically so Vertex settings never bleed into ChatGPT. When using ChatGPT on a remote server where `~/.freehand/auth.json` is absent, Settings offers a **Remote ChatGPT sign-in** helper to open the Web Terminal preset and paste the `http://127.0.0.1:<port>/auth/callback?...` URL back to `POST /api/local/freehand/callback-relay` without exposing tokens. Below it, **Connected agents** lists every detected agent (including run-only **Pi**) with installed/ready chips and sign-in links.
- **Models in the settings file** (All options and Everything): what each model of Eva’s settings file is for, its address, and whether it answers. A model that is switched off in the file shows the `eva lanes on <id>` command to run at the computer, followed by a restart. What answers new chats and what takes over is decided in [Models](models-and-lanes.md#what-answers-and-what-takes-over), so this list has no buttons for it.
- **Who does the work for new runs** (All options and Everything): **Eva chooses** or **Antigravity only**, then the agents installed on the server (with the Antigravity version when it is installed). When the server lists `run_route_first_pick`, you can choose **Eva's first pick** among the installed agents, and go back to the settings file's pick with **Use the settings file's first pick**. Under **Antigravity only** the first pick is kept but not used. When the server refuses a change, the panel shows the server's own sentence under **Not changed**.
- **Phone**: right after the connection panel. **Show a code** makes a one-time code for the iPhone app and shows it with the addresses the phone will try, a countdown, notes on reaching this computer, **Cancel**, and the last phone that connected (or the last browser, when a browser connected last with a code from `eva connect`). Shown when the daemon lists `phone_pairing`. See [Connect the iPhone app](phone.md).
- **Health checks** (under Maintenance): the same results as `eva doctor`, with a row for each model Eva uses. Problems come first. A row Eva can repair says what the repair does and has a **Fix** button; Eva checks again afterwards. **Check again** runs all checks now. If Eva could not read her settings file, a banner at the top of every page links here. See [What Eva repairs](safety.md#what-eva-repairs).
- **Maintenance & Updates**: surfaces local version and platform details, install mode (`installer`, `package`, `bundle`, `cargo`, or `source`), data and `eva.toml` paths, and rollback/update hints (`eva update --check`, with `*.previous` binary backups when `install.sh` / `install.ps1` installed Eva).

![Settings view](images/settings.png)
