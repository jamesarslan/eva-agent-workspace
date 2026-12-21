# Give an agent a workspace

Eva runs on the computer that hosts `eva-d`. Start in **Agents → New agent**. A good first project is a small folder with a text file and a question you can answer yourself. That lets you check the destination, model, tools and permissions before handing over a larger job.

## First run on each computer

Open **First steps → Check permissions** or return to **Device permissions** in Settings. **Work → Start** and **Plan Work** also have **Check permissions** next to each eligible local folder. The initial check uses Eva's own storage. Pick a registered local project and choose **Check read access** to try opening that folder. **Test file creation** creates a temporary file in the selected folder and releases it after the check. It leaves project contents alone. Access to one folder proves nothing about another folder, a different app or a future OS prompt.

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
3. Pick **Start new chats in**. This chooses a default folder. Confirm the actual project in the composer. It remains separate from the computer that supplies a browser or terminal session.
4. In **Models**, choose a main model and reasoning level. Use **Skills & apps** to check skills, app accounts and MCP servers. The nine specialist templates start with no connected apps or MCP servers selected. Existing project and plugin policies still apply.
5. In **Access**, choose read-only or project editing. **Smart** lets Eva Native handle ordinary in-project edits and recognized test commands. Sensitive operations can still require approval. **Safe** on the host takes priority and asks for changes. Full access requires Turbo, a supported local project and an explicit choice for that agent or individual folders. Review the confirmation before saving. External tools have their own permissions.
6. Save and click **Chat**. On a wide screen drag the divider next to **Overview** or use its keyboard control. **Files** previews supported text and images inside the registered project. **Review** shows recorded actions and failures. **Terminal** opens a separate shell only when you start one. It runs under your own account. Closing the panel leaves the shell available in Terminal.

To change the optional companion, open its preferences. Choose the character, color, position, motion and accent on this device. These preferences stay separate from the agent's instructions and permissions.

## Start a team from Chat

Use `/team` by itself or follow it with a task. It opens **Plan Work** locally without sending the text to a model. You can also use **Work → Plan Work**, or ask Eva Native to propose a plan in a direct chat.

> Prepare two jobs for review. In Demo, have the Engineer check the failing import and run its tests. In Guide, have the Researcher compare the examples with the public specification and list outdated entries. Keep the edits in Demo.

Review the proposals in **Suggestions**. A plan holds one to four independent jobs. For each job check the folder, agent, model, account, permission level and expected result. Pick missing local choices yourself. Add a project or create a specialist from the editor if needed. Changes in a different window can require a fresh review.

The final confirmation launches only the reviewed jobs. Each gets its own Work session and history. If a launch response is lost, retry that row in the same plan. Eva checks the ticket before starting anything again. This protection applies to that plan, so check Work before importing a fresh copy. A plan cannot undo a job that already started.

- **Named Eva Native** applies the role's instructions, style and allowed skills to a project-tools session. It keeps Chat history, private notes and screen grants out of the handoff.
- **Named OMP** passes the role with the first assignment to the selected OMP preset. The agent's permitted app accounts constrain the plugin picker. OMP runs its own tools and sign-in. Recheck project and account limits first.
- **Workers** in Chat are different. They return up to four read-only reports for one coordinator to integrate. The coordinator handles writes and tests. Do not assign dependent integration work before the inputs exist.

A plan can be saved as JSON or copied as a `/team` line. It carries the task descriptions, human-readable project and role names and preset hints. It cannot grant permissions or bind local accounts. Check the free text for sensitive details before sharing it.

## Connect Hermes, OpenClaw or OMP

Open **Connections → Connect an assistant** or use the same action in Plan Work. Download the `eva-team` instruction file. Put it in the chosen assistant's skills folder as `eva-team/SKILL.md`. Review a pre-existing file before replacing it.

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

1. Under **Agents → Workspace**, choose **Private browser** or **Linux desktop**, then a screen computer. From Windows or Mac you can choose **Linux desktop** directly and select a saved Linux computer. Leave this off when the agent only needs files. The browser uses its own profile and a private pipe. It does not attach to your usual tabs.
2. On the remote computer, first make sure SSH works under the intended user and verify the host key. Register the connection in **Machines**. In the agent's **Screen** panel run **Check remote setup**. On a supported host the installer checks the matching release and archive digest, installs just the helper under `~/.local/lib/eva/screen`, then checks again. It leaves existing CLI installations in place. There is no system service to enable.
3. Choose **Start screen**. Windows and Linux keep separate browser data per agent. On macOS Eva uses a temporary browser profile to avoid relying on a login Keychain over SSH. Its site data is discarded at shutdown. Do not save passwords in that profile.
4. You start in control. Click inside the screen to use it and press Shift+Escape to leave keyboard control. **Give control → Allow this chat** lets the current Native conversation use the screen. The agent can receive page text and control descriptions. The screen tool does not send the live image to the model. Visible content can still contain private information.
5. Under Smart, review requests to click, type or navigate. Use **Take over** to revoke control before entering sensitive information. A hidden or disconnected viewer loses its grant after about 35 seconds without a check-in. **Stop screen** closes the session. Idle sessions close after 15 minutes.

A Linux desktop uses a virtual X display. It keeps the agent away from your physical mouse and keyboard, but applications still run as the SSH user. Use a separate OS account or virtual machine when that user should have access to fewer files. The chat's project tools, terminal panel and model routing remain on the host running Eva.

## Supervise remote OMP

Choose **Work → Remote sessions** or type `/remote` followed by an optional brief. Pick the SSH computer and a real subfolder of that user's home. Use **Check folder**. The helper compares process locations with that exact folder before resolving paths. It skips nested projects. On a Mac, start in an ordinary project under your home folder and cancel unexpected requests for Keychain or access to other apps’ data. Expand **What does a folder check use?** for troubleshooting. A preview is an explicit request for terminal text. Check the target and redact private details before adding an excerpt to a chat draft.

An optional **Agents → Workspace → Let Eva Native check remote sessions** setting permits one inventory check per direct chat turn in the saved folder. The model receives agent types, pane numbers and availability, without terminal text or command lines. Changing the folder or computer requires a fresh choice. If a check is incomplete, inspect the remote machine before starting a duplicate job.

If an existing pane is a shell or has an ambiguous foreground process, use the remote terminal to manage it. For a new session, choose an available OMP preset. Eva opens a dedicated tmux pane without sending a task. Finish first-run prompts and sign-in on that computer. Review the current pane, choose **Use brief** if needed, review the exact text and confirm before sending. If the pane changes, preview it again. Eva never adds permission-skipping flags. Existing sessions retain their own settings.

## Models, context and research

Use **Connections** for accounts and **Models** for model IDs and presets. A vendor CLI keeps its own sign-in. For **Google Vertex**, choose the Cloud project, region and model you can use. If the check asks you to sign in, run `gcloud auth application-default login` on the computer running Eva. Complete the flow with Google. Keep codes, tokens and credentials out of chats. A successful [Application Default Credentials](https://cloud.google.com/docs/authentication/application-default-credentials) check does not establish a model's availability, [quota](https://cloud.google.com/vertex-ai/generative-ai/docs/quotas) or billing. Test a short task with the intended model before a long run.

**Agents → Models** lets you configure up to three ordered backups for a specific Native model, plus a separate model for read-only workers. Check the recipients before enabling these routes. A backup can receive conversation history, task content and tool descriptions. Review the route in the composer. Changing the primary can pause the saved route. Once output or a tool call has started, Eva stops on a failure instead of replaying the work on a backup. Check any completed actions before retrying.

Leave **Working context** on Auto unless you know the server's allocation. Eva uses a conservative working budget for Vertex and unknown servers, reserves room for the answer and respects smaller learned limits. A manual setting is tied to that main model. It cannot change a local server's memory allocation or repair a provider outage. A long tool turn can continue with shorter excerpts of earlier results. The saved conversation stays intact.

For a research brief, open a direct Eva Native chat with web reading available. Paste one ordinary web link by itself. This turn is restricted to page reading and the research guide when allowed. A page cannot grant access to the project. Ask a separate follow-up to apply findings. Check the citations and conflicting numbers in the original, particularly with small models.

## Keep memory useful

| What to save | Where it belongs |
| --- | --- |
| The agent's job, style and standing rules | Instructions, importable as `SOUL.md` |
| Personal preferences for this agent | **Memory** preferences, up to 1,375 characters, `USER.md` |
| Stable decisions for this agent | **Memory** facts, up to 2,200 characters, `MEMORY.md` |
| A decision that belongs in a particular folder | Opt-in [folder memory](memory.md) |
| Repeatable procedure and checks | A reviewed `SKILL.md` in Market |
| Logs, screenshots and one-off answers | Keep the original session. Find an earlier reply in **Library**. |

Private notes accompany the agent's direct chats across its projects. Keep sensitive project details out of personal preferences. Optional chat search looks for relevant passages in up to 1,000 recent messages from other completed chats for that agent and project. It can send up to four excerpts to the selected model per search. It builds the search index in memory.

Use **Review suggestions** after a successful Native reply. Read and edit proposed instructions, notes, skills and jobs before applying them. A suggestion does not launch a session or change the agent on its own. Eva keeps up to 16 pending suggestions per agent and expires old ones after 30 days. Turn suggestions off in Memory if you prefer to curate everything yourself.

**Export template** saves a local file. Private notes require an extra choice. An import starts a new profile for review. Choose the local model, project, connections and permissions again. Check available skill names before enabling any, especially if two computers have different libraries. Transfer [OMP presets](model-connections.md#move-your-setup) separately. Neither kind of export is a database backup.

## Install and clean up skills

![The starter collection and public skill hubs in Eva Market](images/market-dark.png)

The twelve starter guides work offline. For another source, open **Market**, choose a collection and search. Online sources receive lookup requests. Preview the documents and check their source and terms. A package that relies on scripts, native code, external services or a vendor account may need separate setup. Eva imports supported text documents only. A preview is not an endorsement of a package's instructions. Select a skill in **Agents → Skills & apps** to let that specialist use it.

Open **Market → Review library** to see sizes, assignments and recent use before removing a document. Removing an installed skill revokes its selection on affected agents and leaves conversations intact. The library holds up to 256 installations. **Usage** reports Native calls, reported tokens and skill reads over 7, 30 or 90 days. Missing token counts and work done independently by another CLI cannot be used to calculate a bill.

## Design references

The workflow draws on [Hermes profiles](https://github.com/NousResearch/hermes-agent/blob/main/apps/docs/content/en/user-guide/profiles.md), [bounded memory](https://hermes-agent.nousresearch.com/docs/user-guide/features/memory), [agent screens](https://hermes-agent.nousresearch.com/docs/user-guide/features/bot-screen) and [OpenClaw browser profiles](https://github.com/openclaw/openclaw/blob/main/extensions/browser/src/browser/profiles.ts). The Rust context library carries the [upstream notice](../crates/eva-context/NOTICE.hermes) for the adapted [excerpt logic](https://github.com/NousResearch/hermes-agent/blob/89d051cef4283d8006fb52186e751282c05f9d42/agent/context_compressor_prune.py). Eva's [license](../LICENSE) is unchanged.
