# Memory and long chats

Use a **folder note** for a decision that should follow a project into a new chat. Use **All projects** for something you want to share everywhere, such as a preferred unit of measurement. Keep a detail in the current chat if other chats should not pick it up as a saved note.

## Notes for every chat

Open **Settings → Memory & Best Practices → Notes for every chat**. These short notes go with each chat, except for agents that keep their own memory. Rules go first, then reply styles, preferences and facts. If the notes no longer fit, the list shows which ones Eva leaves out.

Use **Add note for every chat**, **Edit** or **Delete**. A note has at most 240 characters. A longer one is refused instead of cut. If you add a note with a name that is already in the list, Eva says so and replaces the older text only when you save again. After each change, **Undo** puts the earlier text back. An agent can save a note here when you ask it to remember something. The reply then shows **Saved a note to memory** with its own **Undo**. If the note changed again after that, Undo leaves it alone and says so.

Eva Native never writes here directly in two cases. An agent whose shared memory is off drafts the note instead. The same happens when your message has an attached file, or when the agent used a tool that can return text from someone else while answering. That covers project files, file searches, commands, helpers, web pages and plugin results. Both drafts wait in **Review suggestions**. Eva tracks this for the current message only. The Classic engine has no drafts. There an agent whose shared memory is off, or one that answers a message with a file, cannot save the note, and a line under the reply says why.

A command-line agent that has Eva's MCP tools can save a note here directly, because Eva cannot see what it read first. The list marks these notes **Saved by a connected agent**. In a FreeHand chat, an agent whose shared memory is off does not get the memory tools.

## Remember a project decision

1. Open **Settings → Memory & Best Practices → Add folder**. Pick **This computer** and the project folder, then choose **Use this folder**.
2. Check that the selected location is correct and **Use notes for this folder** is on. Choose **Decision**, enter a short title and a note such as “Use the jade finish on the lantern.” Choose **Save note**.
3. Open a new chat in that project and ask “Which finish should I use on the lantern?” Check the same question in a sibling project. The folder note belongs only to the selected folder.

For a shared preference, select **All projects** and turn on **Share notes across projects**. You can also enable **Start new projects with folder memory**. That gives new projects an empty, separate location and leaves existing preferences alone.

## Use folder memory on a paired computer

Folder memory follows the project on the computer running Chat or Work. [Pair the computer over SSH](machines.md) and give it a unique name. The other computer needs a compatible Eva running on macOS or Linux, its local Unix socket enabled, and the `eva` command available to noninteractive SSH sessions. Add the folder there as a visible project under that user's home folder.

1. In **Settings → Memory & Best Practices → Add folder**, choose the paired computer and open the exact project folder.
2. Choose **Check remote memory**. Check the SSH destination, folder, saved note count and current settings. Turn on folder notes and, if you want to capture marked lines, **Save marked decisions**. Choose **Save on** for that computer within two minutes. If the check expires or another tab changes the settings, check again.
3. Open Eva on that computer. Add a note there or send a marked decision. Try a new Chat or Work session in the same project. A sibling project or a folder with the same name on this computer won't receive that folder's notes.

This changes only the two folder settings. Note text stays on the project computer until its own Chat or Work uses it with a selected model. **Keep notes here** saves a local reference for that path. The paired computer cannot read this note through its own folder memory. Eva never copies them across or switches to a local folder if the other computer is unavailable. Turning memory off keeps the notes for later.

## Save a line from a message

Turn on **Save marked decisions** for the selected location. Start your message with one of these lines.

- `Decision: Use the jade finish.`
- `Constraint: The base must fit a 120 mm shelf.`
- `Procedure: Check dimensions before export.`
- `Lesson: A wider base stopped the wobble.`

Eva saves only the first line after a successful Chat reply or an accepted Work message. Keep the text after the label to 400 characters or fewer. Suspected secrets, exact duplicates and extra lines stay out of automatic notes. Each location holds up to 100 automatically saved notes. This step makes no model request.

In a project, automatic notes go only to its enabled folder. If that folder has no permission to save marked lines, the line is skipped. Outside a project, the **All projects** switches control capture.

## Keep notes current

Choose **Edit** to correct a note. When you save a note about the same subject as an existing one, Eva shows both. **Replace this note** keeps the older one in the list and out of recall. **Keep both** leaves them as they are. Use **Use again** to bring a replaced note back. If you delete the newer note, Eva uses the older one again.

Automatic notes that no request matched for 90 days are set aside when Eva starts. Decisions, constraints and notes you wrote yourself stay. Nothing is deleted, and **Use again** restores a note. When a location reaches 100 automatic notes, a notice under the reply tells you that Eva stopped saving marked lines there.

## Group repeated notes for recall

Select a location and open **Recall preview**. The counts show how many automatically saved notes qualify for recall and how many would remain after grouping. For example, `Lesson: Check dimensions.` and `Lesson: Check  dimensions.` differ by one extra space. The preview shows which copy Eva would use.

Turn on **Group repeated notes** to apply this to current and future notes in that location. Eva keeps the highest-rated eligible copy for recall, preferring the most recent on a tie. The switch starts off for each folder and for **All projects**. It never turns on saving or sharing.

Eva compares simple lines of the same type locally, ignoring extra spaces between words. Manual notes, different decisions, capitalization, numbers, paths, quoted text and tabs stay separate. No model is called. Grouping keeps every saved line and rating, so the 100-note limit still applies. Turn grouping off to restore separate recall.

Use **Show more** to review older notes. In **Find a note here**, every search word must occur in the title, text or tags. For example, `lantern 37` narrows the results to notes containing both words, in any order.

## Review what the model can receive

For a Chat question and the first regular Work message, Eva searches enabled notes locally. It matches other forms of the same English word, so `lanterns` finds `lantern`. Closer matches go first. Notes you rated helpful gain weight and older notes lose some, except decisions and constraints. A note that barely matches the request stays out. When two decisions or constraints look alike, the newer one goes first and the model is told to follow it if they disagree. Eva leaves the older one out only after you choose **Replace this note**, because two similar rules can both apply. The combined note block sent to the model is limited to 1,200 characters. Keep important details near the start of a note.

Text without spaces between words, such as Japanese or Chinese, only matches when the note contains the same run of characters.

Use **Helpful** or **Unhelpful** to rate a note. More negative than positive ratings keep it out of automatic recall. Turn off a location to keep its notes for later, or choose **Delete → Delete note** to remove a note. Eva Native refreshes the current notes when resuming a chat. Earlier messages, recorded sessions and material already sent to a provider can still contain the original details.

## Optional shared graph with NeptuneMemory

Use **Plugins → NeptuneMemory (AWS)** only if you already have access to an Amazon Neptune Analytics graph. Eva’s folder notes work independently. Adding the plugin never copies them to the graph.

1. On the Mac or Linux host running Eva, check your trusted [NeptuneMemory 2.45.2 checkout and setup guide](https://github.com/aws/neptune-memory/blob/bcf9ead3b178254723acdb7177e359a0bc7009ba/skills/neptune-memory-get-started/SKILL.md). Eva expects the standard `~/.local/bin/neptune-memory` launcher, the checkout’s Python environment and the default vendor registry. Keep the installation private to its owner. Eva checks the launch scripts and package metadata. It never runs vendor setup, deploys a graph or changes your agent configuration.
2. Run `neptune-memory graph list` as the same host user. Check the graph, region and AWS profile. In Plugins enter only its **Registered graph alias**, such as `studio`. Add a new account for a different alias or to replace an older endpoint connection. Unshare before remapping an alias in NeptuneMemory.
3. Connect and review the tools before sharing. Starting the server can contact AWS to verify your identity. A successful tool list does not test graph queries. In a terminal, use `eva plugins test <account>` for prerequisites and `eva plugins tools <account>` to start the server and list tools.

**There is no read-only mode.** Even a query such as `GraphSearch` can start a billable session. Tools such as `DecisionRecord` and `Submit` can change shared data or dispatch work. Grant only the tools you intend to use. Check your AWS permissions and costs first.

Each connection uses a private temporary working folder and a fresh vendor session. An Eva project grant controls access to the plugin, without binding the graph to that folder or enforcing a graph scope. The server uses the host’s configured vendor and AWS files. Eva does not forward AWS environment keys. Agents that run with an isolated home may lack the required setup.

## Continue a long chat

- **Eva Native** can shorten older tool results and ask the model to summarize earlier turns when space runs low. Your newest message is always sent whole, and a shortened result says that a part was left out, so that the model can ask for it again. This can count toward provider usage. The summary belongs to that session. The saved conversation remains available.
- **Classic** normally sends the six most recent questions and replies.
- **Command-line agents with a saved account** receive recent complete messages from the same chat, up to 200 messages and 64 KiB of formatted text. A notice below the reply tells you when some or all prior messages did not fit. Restate any detail needed for the next answer.

When you [switch the agent or account](more-coding-agents.md#switch-in-chat), review who will receive your earlier questions and replies. Eva refuses an oversized handoff. Start a new chat with the details you want to share. Moving an existing chat to another project keeps its questions and replies, so use a new chat if those should stay separate.

FreeHand starts a fresh session if a saved named chat has no recorded folder or its folder has changed. Its previous messages remain in Eva.

## Manual compaction

An explicit compact request for an agent’s default conversation uses up to 12 recent questions and replies, with up to 320 characters from each. It needs at least four messages and may call a configured model. It skips protected conversations. Only that agent’s default conversation automatically recalls its saved summaries. An explicit archive search can still find them. Imported reference material remains shared.

## Recap a chat and review an assistant’s notes

In an idle Chat, choose **+ → Recap and memory**. Edit the preferences and decisions
that belong to the selected assistant. Save to apply your edits. To remove an entry, delete
the text and save. These notes can accompany later requests to the assistant’s model.

With a local adviser configured, **Recap this chat** requests a temporary summary of up
to ten recent exchanges in this conversation. Eva skips file attachments, incomplete
exchanges and messages flagged by the memory secret check. It uses up to 500 characters
from each message. Missing context can change the meaning, so check corrections and open
questions against the conversation. The adviser cannot run tools or save anything.
If you see a message you wrote, **Add my words to the draft** copies it into the editor.
Edit it before saving. Closing the window discards the draft.

For a saved conversation, you can also turn on **Prepare a local recap when this chat goes quiet**.
Once a minute, Eva checks for a new answer at least a minute old in the visible chat.
She waits while you have a draft. Open the panel again to read the recap. The tab keeps
only the latest result in memory. Changing chats or signing out turns this off.
If the local adviser was busy, use **Recap this chat** to try again.

On a hosted site, the [hosted Chat owner](hosting.md#create-assistants-in-hosted-chat)
can use these controls. Recaps use the adviser on the host. A busy adviser will not
send a recap request to another provider.
