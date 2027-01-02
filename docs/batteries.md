# Which tools do I need?

Eva calls its built-in tools, optional downloads and connections **batteries**. Start with one task. To find a line of code, open a project and ask Eva where a message comes from. Code search is already there. To look up current release notes, check web search first.

Open **Tools → Setup guide** to explore the choices and copy the command you want. Copying a command leaves your setup unchanged.

In the terminal, run `eva batteries show` for a short guide. Try `eva batteries show documents` for an example and setup details. Both work without a model or network request. Run `eva batteries` to see which tools are ready on this computer.

## Choose a setup

- **Manual** leaves downloads up to you. You can install one tool at a time.
- **Balanced** covers SearXNG, Firecrawl Local, documents, code search, memory, skills and plugins. Preview it with `eva batteries show balanced`. Some tools may already be available. Others need a running app, Docker, Cargo or an account.
- **All** offers the available downloads that need no sign-in. This can include larger tools for speech, video, the desktop and 3D models. Check the list and download size first.

The setup choice controls what Eva can use. Your [permission mode](safety.md) controls when Eva asks to use it.

## Pick a tool

| What you want to do | Name for the terminal | What to expect |
|---|---|---|
| Find current sources | `search` | Your search service receives the words of your query. |
| Run your own search service | `searxng` | Docker runs it here. It forwards queries to search engines. |
| Read a link you have | `reading` | Built in. The website sees the request. |
| Extract page text locally | `firecrawl` | Cargo builds the reader here. It contacts the public site. |
| Check a page that needs interactivity | `browser` | An optional browser and driver can open and interact with sites. |
| Compare reports | `documents` | Several office formats work directly. PDF text uses `pdftotext`. |
| Review a screenshot | `pictures` | Use a model that can see images. Crop private details before sending. |
| Make a chart, picture or PDF | `visuals` | Built in. Eva draws the picture or lays out the document on this computer. |
| Create a photograph or artwork from a description | `image-generation` | Choose **Models → AI images** on the computer running the agent. |
| Find a moment in a recording | `video` | Video tools use FFmpeg. Frames and text may go to the model. |
| Locate a function in a project | `code-search` | Built in. Matching lines may go to the model. |
| Reuse preferences | `memory` | The full app stores notes for later chats. Review them with `/memory`. |
| Reuse a set of instructions | `skills` | Choose a starter kit or add a project skill. Review it before use. |
| Look up a ticket | `mcp` | Connect an account in Tools. Each service receives the inputs for its calls. |
| Build a 3D preview | `sculta` | Install the local engine, then run `eva sculta spec` for the scene format. |
| Work in a desktop app | `computer-use` | Requires a helper and system permissions. Screenshots may go to the model. |
| Dictate a message | `voice` | Allow microphone access and set up speech recognition. Check the text before sending. |

Tool availability depends on your platform and edition. The terminal-only edition leaves out computer use and voice. Even a tool that runs locally can return information to a model on another computer. Choose a model and an account that fit the material you plan to use.

`eva batteries try mcp` asks ready plugin servers for their tools. It skips paused accounts, accounts off for Eva, and accounts limited to an agent, chat or project. Check browser access separately with `eva batteries try browser`. Neither check uses your personal Chrome session.

## Make a chart, picture or PDF

Try “I studied 3 hours on Monday, 5 on Tuesday and 2 on Wednesday. Show the difference in a chart.” For a printable version, ask “Make a PDF with the daily hours and the total.”

Eva can choose a visual when it helps explain the answer. The battery is built in. Creating a reply attachment needs no shell command, project edit or permission to send messages.

- In Native Chat and Native Work, the file appears with the reply.
- In an owner’s Chat with a connected command-line agent such as OMP or Pi, Eva can attach one picture or PDF with a caption even when the agent has no tools. Use Chat mode for this. Plan mode leaves it out.
- In a local Native terminal session, Eva saves the file under its own data folder and gives the model the path to share with you. The terminal tool is unavailable with `--sandbox-commands`.

| Output | What fits |
| --- | --- |
| PNG bar chart | Up to 24 labels and values in one unit |
| PNG schedule or table | Up to 8 columns and 40 rows with short cells |
| PNG illustration | Up to 96 shapes, including circles, rectangles, lines and text |
| PDF | Up to 16 pages with 16,000 characters of text and a table of up to 160 rows |

Keep the labels short and use plain text without emoji. A long table may fit better in a PDF. Each generated file can be up to 8 MiB. The model still receives the data you ask it to illustrate.

Run `eva batteries show visuals` for a quick guide. Use `eva batteries try visuals` to check a sample PNG and PDF locally without a model or a message to anyone.

### Give another agent the same tool

Agents connected through `eva mcp serve` or Eva’s HTTP MCP server can call `eva_create_visual`. To offer only this tool, configure the agent to start `eva mcp visuals` as a standard input/output MCP server. Use `eva` as the command and `["mcp", "visuals"]` as the arguments. The tool returns the picture or PDF in its result. It cannot open files, choose a recipient or use a connected account.

An agent can make the study chart with this input.

```json
{"kind":"chart","title":"Study time","labels":["Mon","Tue","Wed"],"values":[3,5,2],"unit":"h"}
```

In [linked WhatsApp chats](messaging.md#get-a-chart-picture-or-pdf-in-a-reply), Eva can reply with a visual directly to the person who asked. Sending from Native Chat to saved WhatsApp recipients has its own approval.

## Choose an AI image model

Open **Models → AI images** on the computer that runs the agent. Choose **Check accounts** to check the installed programs and cloud setup. A check creates no image. Only a real request confirms quota and access to a particular model.

| Choice | How it works |
| --- | --- |
| Automatic | Checks for a ChatGPT subscription in Codex first, then a Google AI sign-in in Antigravity. If neither is available, the request stops. |
| ChatGPT or Google AI | Uses only the selected vendor program and its own sign-in. The program chooses its built-in image engine. A plan may limit image generation. |
| Vertex AI | Uses the selected image model and bills the first enabled Google Cloud project set up with application default credentials. The local sign-in reference stays on this computer. |
| Off | The initial state. Turning images off also clears the MCP and WhatsApp switches. Charts, drawings and PDFs still work. |

Set a daily limit from 1 to 1,000 attempts and choose **Save image settings**. The limit covers all users and programs on this installation and resets at midnight UTC. A failed or interrupted attempt counts too. Eva chooses a provider before sending the prompt and does not retry through a different account. Saving a new model replaces the previous choice for everyone using this installation. Other computers keep their own settings.

Try “Create a watercolor of two yellow canoes on a lake at dawn.” The provider receives the description and may keep the request or result. Keep private details out of it. The model writing your answer can be different from the one making the image. Native Chat and Work use the session’s access rules. In **Ask for everything** the request needs approval. **Read only** Work cannot generate an image. A connected command-line agent in Chat can still return a local drawing or PDF when Safe or restricted to drafts. An external program may apply additional rules.

If the Google Cloud project or sign-in reference changes, Eva blocks an update to a saved Vertex choice. Turn AI images off, check your cloud setup and choose the model again to confirm the new destination.

- **Agents connected by MCP** offers `eva_generate_image` to an agent using `eva mcp serve`, the owner’s HTTP MCP endpoint or `eva mcp visuals --images`. A read-only MCP server omits it. Each call checks the setting again. Restart the client if it has cached the old tool list.
- **Replies to allowed WhatsApp contacts** lets those contacts request an original image in the same chat. A reply uses the shared allowance without a separate dashboard prompt.
- Use `eva batteries show image-generation` for help. The tool takes a `prompt` of up to 2,000 characters and an optional `aspect_ratio` of `1:1`, `3:2`, `2:3`, `16:9` or `9:16`. It returns one PNG up to 8 MiB. The vendor program may choose the closest shape it supports.

## Install, check or remove one tool

Run `eva batteries install documents` and review what Eva offers. Stop at the prompt if you want to keep your current setup. Use `eva batteries try documents` for a live check. A broad `eva batteries try` can contact websites and plugins. Use a tool name to narrow the check.

Use `eva batteries remove documents` to remove what Eva installed for that tool. See [battery commands](commands.md#eva-batteries) for the other options. To talk to an agent from your phone, see [Telegram and WhatsApp](messaging.md).
