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
| Find a moment in a recording | `video` | Video tools use FFmpeg. Frames and text may go to the model. |
| Locate a function in a project | `code-search` | Built in. Matching lines may go to the model. |
| Reuse preferences | `memory` | The full app stores notes for later chats. Review them with `/memory`. |
| Reuse a set of instructions | `skills` | Choose a starter kit or add a project skill. Review it before use. |
| Look up a ticket | `mcp` | Connect an account in Tools. Each service receives the inputs for its calls. |
| Build a 3D preview | `sculta` | Install the local engine, then run `eva sculta spec` for the scene format. |
| Work in a desktop app | `computer-use` | Requires a helper and system permissions. Screenshots may go to the model. |
| Dictate a message | `voice` | Allow microphone access and set up speech recognition. Check the text before sending. |

Tool availability depends on your platform and edition. The terminal-only edition leaves out computer use and voice. Even a tool that runs locally can return information to a model on another computer. Choose a model and an account that fit the material you plan to use.

## Install, check or remove one tool

Run `eva batteries install documents` and review what Eva offers. Stop at the prompt if you want to keep your current setup. Use `eva batteries try documents` for a live check. A broad `eva batteries try` can contact websites and plugins. Use a tool name to narrow the check.

Use `eva batteries remove documents` to remove what Eva installed for that tool. See [battery commands](commands.md#eva-batteries) for the other options. To talk to an agent from your phone, see [Telegram and WhatsApp Business](messaging.md).
