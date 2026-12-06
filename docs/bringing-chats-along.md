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

`eva history` reads session histories kept on this computer by five agent tools:

- **OMP**
- **Pi**
- **Claude Code**
- **Codex**
- **opencode**

List earlier sessions for the current folder (or pass an explicit folder path):

```sh
eva history
eva history /home/user/demo-repo --harness "Claude Code" --limit 10
```

Read one session as plain turns, print the command to resume it in its original tool (without running it), or carry it over into an Eva session:

```sh
eva history show <ID>
eva history resume <ID>
eva history carry <ID>
```

## What is carried over and what is not

**Carried over:**

- Plain user and assistant message turns in order.
- The conversation title, timestamps, and source tool label.
- The workspace folder path you choose (or the current folder by default) so you can continue the conversation in `eva chat --session <ID>` or `eva run --session <ID>`.

**Not carried over:**

- File attachments, images, or binary artefacts from the original service.
- Vendor credentials, API keys, or sign-in tokens.
- Live tool execution state or remote sync back to ChatGPT, Claude, or another agent tool.

## Antigravity and the Gemini command-line tool

Eva **never** reads Antigravity's or the Gemini command-line tool's own private folders. Their sign-ins, credentials, and histories stay exclusively with the vendor's tool.
