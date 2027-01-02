# Give an agent a workspace

Eva runs on the computer that hosts `eva-d`. Start in **Agents → New agent**. A good first project is a small folder with a text file and a question you can answer yourself. That lets you check the destination, model, tools and permissions before handing over a larger job.

## First run on each computer

Open **First steps → Check access** or choose **Check access** in Settings. **Work → Options…** and **Plan work** also have **Check permissions** next to each eligible local folder. The initial check uses Eva's own storage. Pick a registered local project and choose **Check read access** to try opening that folder. **Test file creation** creates a temporary file in the selected folder and releases it after the check. It leaves project contents alone. Access to one folder proves nothing about another folder, a different app or a future OS prompt.

| Where Eva runs | What to check when access fails |
| --- | --- |
| Windows | Run Eva under the account that owns the folder. To register another drive, use **Add project folder…** in the tray or `eva project add "C:\Projects\demo"` in a local terminal. Check the drive, folder permissions and Windows Security protection history. If [Controlled folder access](https://learn.microsoft.com/en-us/defender-endpoint/controlled-folder-access-overview) blocked the program, review the exact executable before allowing it. |
| macOS | Check [Privacy & Security → Files & Folders](https://support.apple.com/guide/mac-help/mchld5a35146/mac) for the application macOS identifies. A background SSH session has its own access. For a remote account check [Remote Login](https://support.apple.com/guide/mac-help/allow-a-remote-computer-to-access-your-mac-mchlp1066/mac). Try an ordinary project under the account's home directory first. Leave broad disk access off. Cancel unexpected Keychain or other-app data prompts. |
| Linux | Check the service user, directory read and traversal permissions, write access, mount state and free space. For a virtual desktop, run the screen check and install only the missing packages for your distribution. The browser also works without a desktop session. |

Review a permission at the point where it is needed. The OS may ask you to allow access from the desktop or to reopen the app. **Check again** after a change. Eva does not grant itself OS permissions. A screen on another computer uses the account you connect to there.

## Make a specialist

![Agents and their permissions in a sample workspace](images/agents-dark.png)

1. Choose **Engineer**, **Researcher**, **Interface reviewer**, **Inbox assistant**, **Coordinator**, **Tutor**, **Session operator**, **Model reviewer** or **Librarian**. Each starts with editable instructions, a style and a small set of built-in skills. **Blank** keeps the standard choice of skills.
2. Give the agent a name. Pick a portrait, shuffle its style and color, use initials or upload a picture. The pixel portrait is generated locally from the name. Pin frequently used agents in Chat.
3. Pick **Start new chats in**. This chooses a default folder. The message box shows the actual project. It remains separate from the computer that supplies a browser or terminal session.
4. In **Models**, choose a main model and its level in the [menu of models](model-connections.md#choose-a-model). Use **Skills & apps** to check skills, app accounts and MCP servers. The nine specialist templates start with no connected apps or MCP servers selected. Existing project and plugin policies still apply.
5. In **Access**, choose read-only or project editing, and whether the agent **may use the internet**. That switch starts off for a new agent that may only read. See [What an agent can send out](safety.md#what-an-agent-can-send-out). **Smart** lets Eva Native handle ordinary in-project edits and recognized test commands. Sensitive operations can still require approval. **Safe** on the host takes priority and asks for changes. Full access requires Turbo, a supported local project and an explicit choice for that agent or individual folders. Review the confirmation before saving. External tools have their own permissions.
6. Save and click **Chat**. On a wide screen drag the divider next to **Overview** or use its keyboard control. **Files** previews supported text and images inside the registered project. **Review** shows recorded actions and failures. **Terminal** opens a separate shell only when you start one. It runs under your own account. Closing the panel leaves the shell available in Terminal.

The optional [companion](web.md#companion) has its own preferences on this device. They stay separate from the agent's instructions and permissions.

## Start a team from Chat

This is about jobs in project folders that start now. For agents that work on a schedule and hand their results to each other, see [A team that works by itself](routines.md#a-team-that-works-by-itself).

Use `/team` by itself or follow it with a task. It opens **Plan work** locally without sending the text to a model. You can also use **Work → Plan work**, or ask Eva Native to propose a plan in a direct chat.

> Prepare two jobs for review. In Demo, have the Engineer check the failing import and run its tests. In Guide, have the Researcher compare the examples with the public specification and list outdated entries. Keep the edits in Demo.

Review the proposals in **Suggestions**. A plan holds one to four independent jobs. For each job check the folder, agent, model, account, permission level and expected result. Pick missing local choices yourself. Add a project or create a specialist from the editor if needed. Changes in a different window can require a fresh review.

The final confirmation launches only the reviewed jobs. Each gets its own Work session and history. If a launch response is lost, retry that row in the same plan. Eva checks the ticket before starting anything again. This protection applies to that plan, so check Work before importing a fresh copy. A plan cannot undo a job that already started.

- **Named Eva Native** applies the role's instructions, style and allowed skills to a project-tools session. It keeps Chat history, private notes and screen grants out of the handoff.
- **Named OMP** passes the role with the first assignment to the selected OMP preset. The agent's permitted app accounts constrain the plugin picker. OMP runs its own tools and sign-in. Recheck project and account limits first.
- **Use helpers** in Chat is different. Helpers return up to four read-only reports for one coordinator to integrate. The coordinator handles writes and tests. Do not assign dependent integration work before the inputs exist.

A plan can be saved as JSON or copied as a `/team` line. It carries the task descriptions, human-readable project and role names and preset hints. It cannot grant permissions or bind local accounts. Check the free text for sensitive details before sharing it.

## Connect Hermes, OpenClaw or OMP

Open **Connections → Connect an assistant** or use the same action in Plan work. Download the `eva-team` instruction file. Put it in the chosen assistant's skills folder as `eva-team/SKILL.md`. Review a pre-existing file before replacing it.

| Assistant | Install and verify |
| --- | --- |
| [Hermes](https://hermes-agent.nousresearch.com/docs/user-guide/features/mcp) | Use the profile's skills directory, normally `~/.hermes/skills` for the default profile. On the computer with both CLIs, run `hermes mcp add eva-planner --command eva --args mcp planner` and review the discovered tool. |
| [OpenClaw](https://docs.openclaw.ai/tools/skills) | Use `skills` in one agent's workspace or `~/.openclaw/skills` for a shared skill. Check `openclaw skills info eva-team` and start a fresh conversation. The skill works without adding a gateway connection. |
| [OMP](https://github.com/can1357/oh-my-pi/blob/main/docs/mcp-config.md) | Put the skill in `.agents/skills` in the project. Merge the entry below into the project's `.omp/mcp.json` or the user's `~/.omp/agent/mcp.json`. Use `/mcp reload` and `/mcp list` to check it. |

```json
{
  "mcpServers": {
    "eva-planner": { "command": "eva", "args": ["mcp", "planner"] }
  }
}
```

The planner needs `eva` on that computer's PATH. It offers only `eva_work_plan` over standard input and output. It does not need Eva's API token. `eva mcp planner --skill` prints the instructions. The assistant can also prepare the plan using just the skill. Copy its `/team` line into Chat and press Enter to review it. Keep credentials and absolute paths out of portable plans. The full `eva mcp serve` has additional powers, including access to the configured workspace.

## Give the agent a screen

The short way: ask in a chat with Eva Native, for example *open example.com and show me* or *see what it searches*. When the agent has no open browser for this chat, one button stands under the answer: **Open Eva's browser**. That press turns the private browser on for this agent, starts it beside the chat, gives this chat control of it and goes on with your question. The card says before it what the agent may do there. **Use my own Chrome** on the same card is the other choice. The button works only on the computer running Eva, and only a person can press it: not a model, a routine or a message from a phone. A chat that controls the browser searches and opens pages there when you want to watch.

To choose another screen, or another computer:

1. Under **Agents → Workspace**, choose **Private browser** or **Linux desktop**, then a screen computer. From Windows or Mac you can choose **Linux desktop** directly and select a saved Linux computer. Leave this off when the agent only needs files. The browser uses its own profile and a private pipe. It does not attach to your usual tabs. For those, share [My Chrome](plugins.md#using-your-own-signed-in-chrome) and ask in a chat with Eva Native.
2. Add the other computer under **Computers** with the user that should run the screen. In the agent's **Screen** panel run **Check remote setup**, or choose **Screen setup** in the menu of its card. On a supported host the installer checks the matching release and archive digest, installs just the helper under `~/.local/lib/eva/screen`, then checks again. It leaves existing CLI installations in place. There is no system service to enable. The check also asks the helper which language it speaks, because a helper with the same version number can still not fit an Eva that is not published yet. In that case the setup says that no matching helper has been published. If somebody put the helper there by hand and it does not fit, choose **Replace it**: the old file stays beside the new one as `eva-d.old`.
3. Choose **Start screen**. Windows and Linux keep separate browser data per agent. On macOS Eva uses a temporary browser profile and discards its site data at shutdown, unless **Keep sign-ins** is on for that agent. With it on, the agent has its own lasting profile that does not use your login Keychain. On a Mac the first start asks to get [a small browser](#the-small-browser-on-a-mac).
4. You start in control. Click inside the screen to use it and press Shift+Escape to leave keyboard control. **Give control** lets the current Native conversation use the screen; what that means stands beside it. The agent reads a page as text with numbered buttons, links and fields, and uses them by number. When a page has changed, it is told to look again. The live picture is only for you and never goes to the model. Page text can still contain private information.
5. Under Smart, the agent looks, scrolls, waits, opens public pages and clicks plain links and buttons on its own, and asks before it types. [Safety](safety.md#an-agents-own-browser) lists what asks. The request says what will happen, for example *Type in "Search" (field) on www.example.com*, and the place is marked on the picture. You can answer in the chat, next to the picture or in full screen. **Allow this kind for the session** covers plain clicks on this site only. **Allow everything for this session** also covers typing and choosing, but not private fields, sending, buying or deleting (see [Safety](safety.md#allowing-everything-for-one-session)). Typing, choosing, sending a form, downloads and anything that looks like paying, sending, deleting or signing in still asks each time. Eva judges that from the words on the page, so read a request before you approve it. Eva does not let an agent fill in a field it recognizes as a password, a code or card details. Use **Take over** to revoke control before entering sensitive information. A request that was still waiting expires. **Stop screen** closes the session. Idle sessions close after 15 minutes, and their pages come back when you start the screen again.

The picture is live while you look at it and costs next to nothing while the page stands still. **Large view** gives it most of the window, and **Full screen** all of it. If a page cannot be shown, Eva names the site and the reason until you go somewhere else. The browser never opens an address with the port that Eva itself uses. The screen can be seen only on the computer running Eva, so a phone does not offer it.

When you close the window or load the page again, the agent does nothing more on the screen. When you only hide the page, that happens after about 35 seconds. The next step then waits up to 15 seconds for you to come back. An answer that still runs keeps its screen for three minutes, so it goes on there as soon as the page is open again. Otherwise it goes on without the screen: it searches the web and reads public pages. When it could finish that way, nothing more is asked. Otherwise one sentence under the answer says what happened, with one button that continues in a new message: **Go on** while the chat still has control, **Give control and go on** after you took over, and **Open Eva's browser** after the screen was stopped or closed by itself. The panel beside the chat shows the same button. If the browser program stops, Eva starts it again once and says so. The pages that were open are gone, and no step is repeated.

You can also just ask what is on the browser. The agent looks at its own browser when this chat controls it, and otherwise at [your Chrome](plugins.md#using-your-own-signed-in-chrome) when that is shared with it. When neither is possible, it says so in one sentence with the button from above. In an empty tab it says that no page is open.

If an answer fails or is stopped, the steps that were carried out stay listed under your question. **Try again** shows them again before you send the question once more. After a restart of Eva, an answer of Eva Native offers **Go on** instead: the agent still knows its finished steps, and nothing is sent again until you press it. When only the connection broke, the page finds the running answer again by itself.

### The small browser on a Mac

On a Mac your agents work in a small browser of their own, Google's **Chrome Headless Shell**. They never use your Chrome, Edge, Chromium or Brave for that. macOS counts an app as open when any copy of it runs, also one without a window, so a click on a link or in the Dock would open nothing until the agent is done.

Eva asks once, before the first screen starts. **Get it** downloads about 100 MB from Google's address for test browsers. Eva compares size and checksum before she unpacks anything, and keeps the browser in her data folder, where it takes about 210 MB. You can also get it under **Settings → Health checks** or in **Folders and agent screens**. In a terminal `eva doctor small-browser --fix` gets it. The screens, **Eva Browser Tests** and the plugins Playwright and Chrome DevTools share this copy. Another Mac that runs screens for your agents asks for its own copy and gets it itself.

Without it your agents open no pages, and Eva says what is missing. A routine never downloads the browser. OMP brings a browser of its own and starts your Chrome only when it cannot get that one. When it answers a chat or does a run for Eva, it gets this copy instead, once you have it. In a session of Work it gets this copy only while it has no browser of its own, and in a sandboxed project never, because Eva's folder is closed there.

The browser of an agent runs only while it is needed: it starts with the screen, all chats of the agent share it, and it ends when the screen closes, after 15 minutes without use, or together with Eva, also when Eva is killed. On a Mac one with a page open takes about 130 MB of memory in five processes. When something else holds a copy of your Chrome or Edge without a window, `eva doctor` and **Settings → Health checks** name the program that started it and [can end that copy](safety.md#what-eva-repairs).

The window in which you sign in for an agent needs a browser with a window. Best is **Google Chrome for Testing**: for macOS it is an app of its own, so a link you click elsewhere never opens there. Eva uses the one in your Applications folder. If there is none, she offers it before the window opens, on the page where you start to sign in. **Get the sign-in browser** downloads about 200 MB from Google's address for test browsers. Eva compares size and checksum before she unpacks anything, and keeps the browser in her data folder, where it takes about 380 MB. With **Go on without it** the window is an ordinary Chrome, Chromium or Edge. While that is open and your own is closed, a link you click elsewhere opens there, as its first page says.

Eva closes the window when you press **I've signed in**, when Eva ends, and after an hour at the latest. If you close all its windows yourself, Eva ends the browser about ten seconds later, because on a Mac it would go on without one. If Eva and the small program that watches the window are both killed, it closes at once on Windows and usually at once on Linux, and otherwise at her next start. A site that remembers you there also remembers the small browser. A site that forgets you when the browser closes asks again, so choose to stay signed in. The small browser does not show PDF files. Agents read those with `read_page`.

### Let the agent use your accounts

A setup card in Chat and the agent's **Screen** panel list the sites that need your sign-in. Press **Open sign-in window**, or **Open** next to one site. Eva opens an ordinary browser window with the agent's own profile and without remote control. Its first page has a link to each site. You can press **Open** again at any time: the site comes up in the same window. In the Screen panel you can also type another site.

Sign in there and choose to stay signed in if the site offers it, then press **I've signed in**. Eva closes the window, opens each site in the agent's own browser and shows **Signed in** or **Still asks for a sign-in**. *Signed in* means that the site opened without asking for a sign-in. *Eva could not tell* comes with the reason, for example a site that did not load. Eva never sees the password, and your own browser profile stays untouched. On a Mac turn on **Keep sign-ins** first; a setup card does that for you when the plan needs it. The window opens only on the computer running Eva.

Anything the agent opens afterwards uses those sign-ins, so give it only the accounts it needs. Some services ask for a second check or refuse a new browser. For mail and calendar a connected app in **Connections** is often the smoother way.

A [routine](routines.md#what-a-routine-may-and-may-not-do) can read the websites you list for it in this browser. It borrows the screen for the length of the run and only reads. A routine can use [your own Chrome](plugins.md#routines-in-your-chrome) instead when you choose that for it.

A Linux desktop uses a virtual X display. It keeps the agent away from your physical mouse and keyboard, but applications still run as the SSH user. Use a separate OS account or virtual machine when that user should have access to fewer files. The chat's project tools, terminal panel and model routing remain on the host running Eva.

## Supervise remote OMP

Choose **Work → Remote sessions** or type `/remote` followed by an optional brief. Pick the SSH computer and a real subfolder of that user's home. Use **Check folder**. The helper compares process locations with that exact folder before resolving paths. It skips nested projects. On a Mac, start in an ordinary project under your home folder and cancel unexpected requests for Keychain or access to other apps’ data. Expand **What does a folder check use?** for troubleshooting. A preview is an explicit request for terminal text. Check the target and redact private details before adding an excerpt to a chat draft.

An optional **Agents → Workspace → Let Eva Native check remote sessions** setting permits one inventory check per direct chat turn in the saved folder. The model receives agent types, pane numbers and availability, without terminal text or command lines. Changing the folder or computer requires a fresh choice. If a check is incomplete, inspect the remote machine before starting a duplicate job.

If an existing pane is a shell or has an ambiguous foreground process, use the remote terminal to manage it. For a new session, choose an available OMP preset. Eva opens a dedicated tmux pane without sending a task. Finish first-run prompts and sign-in on that computer. Review the current pane, choose **Use brief** if needed, review the exact text and confirm before sending. If the pane changes, preview it again. Eva never adds permission-skipping flags. Existing sessions retain their own settings.

## Models, context and research

Use **Models** for accounts and models, and **Tools** for apps and tools. A vendor CLI keeps its own sign-in. For **Google Vertex**, choose the Cloud project, region and model you can use. If the check asks you to sign in, run `gcloud auth application-default login` on the computer running Eva. Complete the flow with Google. Keep codes, tokens and credentials out of chats. A successful [Application Default Credentials](https://cloud.google.com/docs/authentication/application-default-credentials) check does not establish a model's availability, [quota](https://cloud.google.com/vertex-ai/generative-ai/docs/quotas) or billing. Test a short task with the intended model before a long run.

**Agents → Models** lets you configure up to three ordered backups for a specific Native model, plus a separate model for read-only workers. Check the recipients before enabling these routes. A backup can receive conversation history, task content and tool descriptions. **Other models when needed** behind **+** shows the route and turns it off for this chat. Changing the primary can pause the saved route. Once output or a tool call has started, Eva stops on a failure instead of replaying the work on a backup. Check any completed actions before retrying.

Leave **Working context** on Auto unless you know the server's allocation. Eva then [works out the size itself](models-and-lanes.md#how-much-context-a-model-gets), reserves room for the answer and respects smaller limits that it finds. A manual setting is tied to that main model. It cannot change a local server's memory allocation or repair a provider outage. A long tool turn can continue with shorter excerpts of earlier results. The saved conversation stays intact.

For a research brief, open a direct Eva Native chat with web reading available. Paste one ordinary web link by itself. This turn is restricted to page reading and the research guide when allowed. A page cannot grant access to the project. Ask a separate follow-up to apply findings. Check the citations and conflicting numbers in the original, particularly with small models.

## Keep memory useful

| What to save | Where it belongs |
| --- | --- |
| The agent's job, style and standing rules | Instructions, importable as `SOUL.md` |
| Personal preferences for this agent | **Memory** preferences, up to 1,375 characters, `USER.md` |
| Stable decisions for this agent | **Memory** facts, up to 2,200 characters, `MEMORY.md` |
| A decision that belongs in a particular folder | Opt-in [folder memory](memory.md) |
| Repeatable procedure and checks | A `SKILL.md` that you reviewed, or a [skill that Eva wrote herself](#skills-that-eva-writes-herself) |
| Logs, screenshots and one-off answers | Keep the original session. Find an earlier reply with **Search**. **Create a skill from this answer…** is in the menu under it. |

Private notes accompany the agent's direct chats across its projects. Keep sensitive project details out of personal preferences. Optional chat search looks for relevant passages in up to 1,000 recent messages from other completed chats for that agent and project. It can send up to four excerpts to the selected model per search. It builds the search index in memory. When you ask what was done on a day, such as today, it lists every other chat of that day with that agent and project, at most 20: how each one began and its last answer. With chat search off, Eva says that it only sees the current chat.

Use **Review suggestions** after a Native reply to read proposed instructions, notes, skills and jobs. Opening a draft leaves the agent and its sessions unchanged. Each agent keeps up to 16 pending drafts plus 6 from reviews of finished work. Drafts expire after 30 days. Discarding one keeps the original chat.

On the hub, a verified Chat owner can review and discard drafts, including from a phone. A verified Work owner can also do this from a desktop browser in Turbo. To keep a fact or preference, choose **Edit memory**, add the text to the notebook, review it and choose **Save notes**. Open Eva on the computer running it to apply other drafts or review setup cards.

### Skills that Eva writes herself

Eva Native writes and improves skills of its own, in direct chats and in Work. You do not have to approve them. Each change shows as one quiet line under the answer or in the session, **Learned:** with the name of the skill, and has **See** and **Undo**. A new skill is there from the next message on, in Chat and in Work. The model gets its name and one line about it, and opens the text when a task fits.

There are two ways to such a line:

- **While it works.** The agent keeps a way that worked, or changes the skill it just used, and says so in its answer.
- **When it is quiet.** After you corrected an answer, said how you want things done, after a command failed and the same program then worked, after a step failed with a skill in use, or after ten or more steps, the model that answered looks back at the work. It changes the skill that was in use, or another fitting one, or adds a supporting file. Only when none fits, it writes one skill for the whole kind of task. The line can appear a minute or more after the answer.

Open **Skills** to find them under **Written by Eva**. Each row says when the skill last changed, where, and how often it was used. You can:

- choose **See** for the text and every change with its difference;
- choose **Undo last change**. If the text changed again after that, Eva leaves it alone and says so;
- choose **Lock**, and Eva never changes that skill. **Unlock** lets her again;
- choose **Put away** to take it out of use, and **Bring back** to use it again.

**Eva learns by herself** has three settings. **On** is the default. **Ask me first** keeps every new skill and every change as a draft until you save it. A draft from a look back in Chat waits under **Review suggestions**, the others wait under **Skills**. With **Off**, Eva writes no skills and does not look back, and the ones she has stay in use. To turn it off for one agent, clear **Let this agent learn by itself** in **Agents → Memory**. That also stops its other suggestions.

Some things are held back:

- Every text passes the check that Eva uses for skills from hubs, and a check for passwords and keys. If one of them finds something, nothing is saved. The skill waits as a draft with the reason.
- Text that the agent read on a web page, in an app or from a helper cannot teach it unseen. If it read some in the same turn, or in the messages that a look back gets, the skill waits as a draft, too.
- A script in a skill is only a file. Running it follows the same approval rules as any other command.
- Your own skills, those of a project folder and those from a hub are changed only after you say yes to a question that shows the difference.
- Messages from other people, in bots and shared chats, never teach Eva. Routines and sandboxed chats never do either.

A look back works like this:

- It starts when the conversation has been quiet for 30 seconds, or at once when you end a Work session. A new message stops it, and Eva tries again when it is quiet. With a model on your own network, it also waits until no other conversation is running.
- It goes to the same model connection as the work and can count toward its usage: one request, and up to eight when it reads and changes skills. Another provider is never used. Each agent looks back at most 40 times a day, and at the same long piece of work at most once in ten minutes. A correction or a wish does not wait for that.
- The model gets the name of the project, the last 12 messages of a chat or the last 20 of a session, up to 40 commands and changed files with the note whether they worked, the names of the skills there are and the text of those it used. It does not get what a tool read or a command printed. In Chat it also gets the names of the tools it used, your saved notes for this agent and the waiting drafts from this project.
- A chat that held a password or key is left out. In Work, only the message or command that held it is left out.
- In Chat it can also draft up to two notes, or a better version of a skill of yours that it used. These wait under **Review suggestions**, marked **From a look back**. Each agent keeps up to 6 such drafts.
- A lesson that still waits for a quiet moment is lost when Eva restarts.

Eva also keeps her skills in order without asking a model. A skill that nobody used for 30 days gets a mark. After 60 days it is put away and never deleted. A skill that you locked, or that a routine names, stays. If two skills are for nearly the same work, the next look back puts them into one. An agent can have up to 60 skills of its own, and Eva remembers the last 20 changes of each.

The texts are in `<EVA_HOME>/skills/<agent>/`, one folder per skill.

**Export template** saves a local file. Private notes require an extra choice. An import starts a new profile for review. Choose the local model, project, connections and permissions again. Check available skill names before enabling any, especially if two computers have different libraries. Transfer [OMP presets](model-connections.md#move-your-setup) separately. Neither kind of export is a database backup.

## Install and clean up skills

![The starter collection and public skill hubs in Eva Market](images/market-dark.png)

The twelve starter guides work offline. For another source, open **Market**, choose a collection and search. Online sources receive lookup requests. Preview the documents and check their source and terms. A package that relies on scripts, native code, external services or a vendor account may need separate setup. Eva imports supported text documents only. A preview is not an endorsement of a package's instructions. Select a skill in **Agents → Skills & apps** to let that specialist use it.

**From a chat or a Work session.** Write "add a video skill" to Eva Native. It searches the six collections, ClawHub and skills.sh, and shows up to three skills under its reply: who made each one, what it holds, which commands it uses, its licence and what Eva's check found. **Read it** opens the whole text. **Add** puts it in your library and gives it to this project or this agent, and **Take it back** undoes that. Eva prefers skills that are only instructions. It leaves scripts out and says so.

- Only the search words leave your computer. Eva refuses names, paths and keys in them. When you did not speak of a skill, the agent can only offer the search, and it starts with your press.
- A skill cannot be added from there when ClawHub's scan calls it suspicious, or when its text holds a private key, runs a script straight from the internet, asks the agent to hide something from you or reads keys of this computer. The check knows common patterns only, so read a skill before you add it.
- Eva takes no skill that brings a `node_modules` folder along, or that tells the agent to run a program as soon as it is added. Fake skills in public lists hide harmful programs that way. This holds for every source on the Skills page too, and Eva skips a skill folder on your computer that shows the same signs.
- When an agent of Eva Native wants to add a skill with a command, such as `npx skills add`, it asks first, also after you allowed new packages. A high place in a public list or a "Safe" badge there proves nothing.
- The model gets the names of the skills and Eva's own findings. The makers' descriptions stay out, because a description can try to steer an agent.
- When nothing fits, the agent can write a skill for you to read and add.

**On the Skills page.** Type a word into the search field. **Search the public hubs for "…"** shows the same kind of results, and **Review** opens the usual preview.

To improve an installed skill, open it in **Market** and choose **Edit skill**. Eva shows which lines change and which agents use the skill. After your review, **Replace installed version** updates it for those agents and **Undo** puts the old text back. **Earlier versions** keeps the last five. You can compare them and put one back. A draft marked **Better skill** in **Review suggestions** opens the same review. Starter skills stay as they are. Use **Make your own copy** to change one.

Open **Market → Review library** to see sizes, assignments, recent use and how the messages ended in which a skill was opened. **Unused for 60 days** lists skills that no agent read in that time. Eva only marks them. Check the list before removing a document. Removing an installed skill revokes its selection on affected agents and leaves conversations intact. The library holds up to 256 installations. **Usage** reports Native calls, reported tokens and skill reads over 7, 30 or 90 days. Missing token counts and work done independently by another CLI cannot be used to calculate a bill.

## Design references

The workflow draws on [Hermes profiles](https://github.com/NousResearch/hermes-agent/blob/main/apps/docs/content/en/user-guide/profiles.md), [bounded memory](https://hermes-agent.nousresearch.com/docs/user-guide/features/memory), [agent screens](https://hermes-agent.nousresearch.com/docs/user-guide/features/bot-screen) and [OpenClaw browser profiles](https://github.com/openclaw/openclaw/blob/main/extensions/browser/src/browser/profiles.ts). The look back after finished work takes ideas from the skill review in [Hermes](https://github.com/NousResearch/hermes-agent/tree/19bc33670d1bec48b015288d8d8d7a05d6f3cfd3) and the memory ranking in [OpenClaw](https://github.com/openclaw/openclaw/tree/aa80485b0d754d78c4b01f8d78d3835a7f1eed66). Its code and request text are Eva's own. The Rust context library carries the [upstream notice](../crates/eva-context/NOTICE.hermes) for the adapted [excerpt logic](https://github.com/NousResearch/hermes-agent/blob/89d051cef4283d8006fb52186e751282c05f9d42/agent/context_compressor_prune.py). Eva's [license](../LICENSE) is unchanged.
