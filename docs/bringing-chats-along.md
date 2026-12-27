# Bringing chats along

Eva can bring earlier conversations into local Eva sessions from two sources:

1. **User-downloaded data exports** from ChatGPT or Claude (`eva import`).
2. **Earlier sessions from other agent tools** already on this computer (`eva history`).

All source files are opened strictly read-only. Nothing is uploaded, and Eva never modifies another tool's history.

## ChatGPT and Claude data exports (`eva import`)

Download your data export from ChatGPT or Claude as a `.zip` archive (or unpack its `conversations.json`). Eva detects whether the file is a ChatGPT or Claude export automatically.

List conversations in an export (optionally filtering by title or count):

```sh
eva import list export.zip
eva import list export.zip --search "local model" --limit 20
```

Carry one conversation over into an Eva session using its full ID or a unique prefix from `eva import list`:

```sh
eva import chat export.zip 11111111 --workspace /home/user/demo-repo
```

Carry every conversation in the export over at once:

```sh
eva import all export.zip --workspace /home/user/demo-repo
```

Running `eva import chat` or `eva import all` more than once is safe: conversations that were already carried over are recognised and not duplicated. When a conversation is carried over, Eva prints the session ID and the command to continue it:

```sh
eva chat --session <SESSION_ID>
```

## Earlier sessions from other agent tools (`eva history`)

`eva history` reads session histories kept on this computer by six agent tools:

- **OMP**
- **Pi**
- **Claude Code**
- **Codex**
- **opencode**
- **Hermes** (only chats that you started in its terminal or desktop app, not those from a messenger or a schedule)

List earlier sessions for the current folder (or pass an explicit folder path), or those of every folder:

```sh
eva history
eva history /home/user/demo-repo --harness "Claude Code" --limit 10
eva history --all
eva history --all --words "login page"
```

`--words` looks in the title, the folder and your first message, and every word has to be there. Eva opens the newest 400 sessions of each tool for that. It does not search everything that was said later. `--all` shows 50 sessions at a time and prints the `--before <ID>` for the next page. A session that has no name is called after your first message.

Read one session as plain turns, print the command to resume it in its original tool (without running it), or carry it over into an Eva session:

```sh
eva history show <ID>
eva history resume <ID>
eva history carry <ID>
```

The ID is enough, whatever folder the session ran in. `resume` also says which folder its command belongs in.

### Sessions that are still open

Two programs must not write to one session. Eva marks a session as **Running** while its own program has it open, and then neither continues it nor names a command for that. You can still start a new chat with its history. What is said in the other program afterwards does not come along.

How Eva knows:

- **OMP and Codex** keep the file of an open session open.
- **Claude Code and Hermes** keep a list of their open sessions.
- **Pi, opencode**, and the others when they show nothing: while the program runs in a folder, its newest session there counts as open. This can also mark a session that you have already left.
- **On Windows** Eva cannot see any of this. Close a session there before you continue it.

### In the web interface

**Session history** shows the sessions of every folder with the same search. **This folder** at the top shows those of one folder. Open a session to read its newest turns, and **Show earlier ones** for those before. Then:

- **Continue** goes on with it in Work. It is offered for OMP, Claude Code and Codex, when nobody has the session open and its folder still exists. A session that Eva already has in Work opens there, also while it is running. **Show earlier** at the top of the Work page brings the turns from before.
- **Start a new chat with its history** copies what was said into a chat with Eva. The original stays as it is.
- **More** has the command for its own program and **Mark ended**, which is only a mark in this list.

A session whose folder is gone can still be read here, and `eva history carry <ID>` can bring it along.

To bring a session into the chat of another agent, choose **Bring a chat along** under the list of chats, name the project folder and press **Bring along** next to a chat. It opens as a chat of the agent you have open. If the folder is one of your projects in Eva, the chat goes there. If your default model is an account from **Models**, Eva asks once before that model reads the chat. Bringing the same chat again opens the one you have. What was said later in the other program does not come along.

## What is carried over and what is not

**Carried over:**

- Plain user and assistant message turns in order.
- The conversation title, timestamps, and source tool label.
- The workspace folder: for a session of another tool the folder it ran in, for an export the one you choose (or the current folder), so you can continue the conversation in `eva chat --session <ID>` or `eva run --session <ID>`.

**Not carried over:**

- File attachments, images, or binary artefacts from the original service.
- Vendor credentials, API keys, or sign-in tokens.
- Live tool execution state or remote sync back to ChatGPT, Claude, or another agent tool.

## Antigravity and the Gemini command-line tool

Eva **never** reads Antigravity's or the Gemini command-line tool's own private folders. Their sign-ins, credentials, and histories stay exclusively with the vendor's tool.
