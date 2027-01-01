# Connect an app

Issues from Linear, pages from Notion, your mail, a database: connect the app once, and Eva can use it in every chat.

## In one step

Open **Connectors**. Choose **Browse** to find an app or **MCP servers** to add a server. Check [app permissions](plugins.md#full-app-access) before connecting. Enter a name such as `Linear`, the address of an MCP server, or the block from its README. Press **Continue**, look at what Eva understood, press **Connect** or sign in.

With `https://mcp.context7.com/mcp` it took a few seconds:

```text
Context7 is ready
2 tools
Eva and Scout can use it. It reads alone and asks before changes.
```

On the computer where Eva runs, you can also just write "connect Linear" in a chat on the page. The same box then appears under the answer. In a terminal: `eva mcp add https://mcp.context7.com/mcp`.

Many apps offer **Sign in with the browser**. You sign in on the page of the app, and Eva never sees your password.

## Use it

Name it in your question: "Use Context7: how do I set a timeout on fetch in Node.js?"

An agent that may not use the app yet says so and shows a button that allows it.

## What it may do

Press **Manage** in **Tools** and then the name of the app. There are three rows, **Reads**, **Changes**, and **Deletes, sends or pays**, and each has three choices:

| Choice | Means |
|---|---|
| **Allow** | Runs without a question, once Eva knows the tool |
| **Ask** | Eva asks you first, as the mode of the chat says |
| **Off** | Agents do not even see it |

Most apps from Eva's list start with reading allowed, and ask for the rest. A server that Eva does not know asks for every step. When you are tired of one question, **Always allow this tool** on the card ends it. For what deletes, sends or pays, only the page of the app can.

In a routine nobody can answer, so there only what is on **Allow** runs.

## Servers you already have

**Found on this computer** lists the MCP servers from Claude Code, Codex, Cursor, VS Code and others. **Use in Eva too** takes one over. Its key or sign-in you give again.

## Next

- [All apps, accounts and settings](plugins.md)
- [A routine each morning](a-routine-each-morning.md)
