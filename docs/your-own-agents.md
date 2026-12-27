# An agent for one kind of work

Eva does everything. An agent of its own is good when you explain the same thing again and again, when one kind of work needs another model, or when somebody should only read and never change.

A few are there already: **Forge** works on code in a separate copy, **Dispatch** writes drafts for your mail, and **Scout** researches.

## Make one

On the computer where Eva runs, open **Search** (`⌘K` or `Ctrl+K`), type "Agents" and press **New agent**. Choose a template, give it a name, press **Create agent**.

We took **Researcher** and called it Paper. Its instructions were filled in, and you can change them:

```text
Check primary sources and compare dates. … Include a short answer,
supporting links beside each claim, and the most important unresolved question. …
```

Then **Chat**, and "Compare the licences of SQLite and DuckDB, with links. Three lines." 17 seconds later, with Gemini 4 Neon:

```text
SQLite is dedicated to the public domain … (SQLite Copyright).
DuckDB uses the permissive MIT License … (DuckDB LICENSE).
Both are free to embed in proprietary software; the main open question is …

Searched 2 times, read 2 pages
```

## What you can set

- **Models:** its own model, for example a small one for simple work.
- **Skills & apps:** what it knows and which apps it may use. With a template some skills are on already. Apps start off.
- **Access:** only read, or change projects, and whether it may use the internet.
- **Memory:** what it keeps between chats.

It starts out much like Eva, with the instructions of its template. You can leave everything else as it is.

## Give it a routine

Say it in the chat with the agent: "Every Monday at 9:00, read the release notes of SQLite and tell me what changed in three lines." You see the days and the times, and nothing starts before you press **Set it up**. [A routine each morning](a-routine-each-morning.md) shows the same in the terminal.

## Next

- [Agents in full](agent-workspaces.md)
- [Connect an app](connect-an-app.md)
