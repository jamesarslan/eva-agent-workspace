# Projects

A project is a folder on the computer Eva runs on. Chats can belong to a project: a chat in a project works in that folder, and the chat history is grouped by project.

Projects are optional. The list beside the page has all chats and Work by day, and under **Projects** a folded group for each project.

## Adding a project

To start from an empty folder in the web interface, choose **First steps → Choose folder**. Browse to the parent folder, select **New folder** and enter one name. **Create project** creates that child folder on the Eva host. Choose an existing folder directly to add it instead. Creating a folder never replaces an existing item. [Folder memory](web.md#folder-memory) can be enabled separately.

You can also ask for it. Tell Eva Native in Chat to work in a folder, or to create one, and [one card](work.md#work-in-a-folder-from-chat) adds the project and starts the work. **New folder…** in **Start a Work session** creates an empty one in your home folder.

Choose where to add the project.

- **Web interface:** in Chat, choose **Add project** above the chat history. The dialog lists folders Eva already knows first (folders used by a code factory, folders with coding sessions, and agents' own folders), one tap each. Below that, a folder picker starts in your home folder: open folders one by one, follow the path at the top to go back, and choose **Add "…" as a project**. Folders that hold a Git repository are marked "code"; folders that are already projects are marked "project". The last field takes a pasted path.
- **Phone app:** the same steps, from the chat list, in versions that support projects.
- **Windows tray** — right-click Eva and choose **Add project folder…**. Select an existing folder in File Explorer. Work opens with the new project.
- **Command line, on the computer Eva runs on:**

  ```sh
  eva project add ~/code/web-app
  eva project add /srv/shared/docs --name "Shared docs"
  ```

The name defaults to the folder's own name. Each folder can be one project only; adding it again says which project it already is.

### Adding a folder on Windows

Open **Chat → Add project** and check the home folder shown under **Choose a folder**.
You can browse from there or right-click a folder in File Explorer, choose **Copy as path**,
and paste it into the dialog. For example, `"C:\Users\demo\dev\My project"` works with or
without the quotes when Eva's home is `C:\Users\demo`.

For another drive, use **Add project folder…** in the Windows tray or run
`eva project add "D:\code\My project"` on the computer running Eva.
Both use a Windows named pipe restricted to the owner. The pipe accepts one existing
folder at a time. Adding a project leaves the files and permission settings alone.
If the service has local communication disabled or requires a Cloudflare Access email,
the Windows tray option is unavailable. The browser stays inside the home folder.

![Add project with a Windows home folder and File Explorer instructions](images/add-project-windows.png)

### Which folders can be projects

- From the web interface and the phone app, only folders **inside your home folder**. Links are followed first, so a link inside your home folder that points somewhere else is refused. Hidden folders (names starting with a dot) are not listed and cannot be added from there.
- On the computer running Eva, `eva project add` can use the local Unix socket or Windows project pipe to add an existing folder outside your home.
- Never your home folder itself, the top of a disk, Eva's own data folder, a folder inside it, or a folder that contains it. This keeps Eva's sign-in token and other private files out of reach of a chat's file tools.

The folder picker lists folder names only, never files, and shows at most 500 folders per level.

## What a chat in a project does

When a chat belongs to a project:

- **Its file tools work in the project's folder.** With Eva's own chat engine (`chat_engine = "harness"`, the default), reading, searching, and writing files happen inside the project folder instead of the agent's own folder. The agent cannot reach outside it.
- **The agent knows the project.** Each answer is told the project's name and its folder.
- **Runs start in the project's folder.** When the chat asks Eva to start a Workbench run and names no folder, the run starts in the project's folder instead of your main project (`default_repo`). This holds for both chat engines. A folder the chat names, or the scratch folder asked for by name, still wins. See [Who does the work](who-does-the-work.md#which-folder-a-run-works-in).
- **Nothing else changes.** The agent keeps its own permissions and approval rules. A read-only agent stays read-only in a project; commands that need your approval still ask for it.
- **The safety level still decides what asks first.** A project folder is your real folder, not a work copy. At the Safe level (the default) every change a chat wants to make in it waits for your answer; from Balanced up, an agent that may write files does so without asking. See [Safety](safety.md#the-safety-level).
- **A missing folder stops the chat, plainly.** If the folder was moved or deleted, the chat answers with a short note naming the project and the folder, and does nothing else. Put the folder back, or move the chat to another project or to no project.

### What projects do not change yet

- The classic chat engine (`chat_engine = "classic"`) and command-line model lanes have no file tools; they do not use the project folder for files. Runs they start do use it. A missing folder still stops their turns with the same note.
- Routines ignore projects.
- Moving a chat to another project makes its next answer start fresh in the new folder. The messages are kept and shown; only the engine's saved working state for that chat is reset. Renaming a project does not update chats that are already open until they move or start again.

## Project folders are run folders

While a project is switched on, Eva may start Workbench runs in its folder and in folders inside it, from anywhere a run can be started: a chat, the "New run" form, the message bot or the API. The folder shows in the "New run" form's folder list marked "project". This needs no setting and no restart. Links and `..` are followed first, so a link inside the project folder that points somewhere else does not count. See [The folders a run may start in](who-does-the-work.md#the-folders-a-run-may-start-in).

A switched-off or removed project's folder is not a run folder (unless it is also your main project or listed under `[workbench] run_folders`). A chat in a switched-off project that asks for a run without naming a folder gets a short note saying the project is switched off, and nothing starts.

## Work sessions in a project

A project is also where [Work sessions](work.md) run: a coding tool such as omp working in the project's folder while Eva asks you before the steps you did not allow. Start one from the project's row in **Work**, or with `eva work start <project> "<first message>"`.

## Per-project OS sandbox

Each project has a **Sandbox** switch (off by default). It applies to the project's [Work sessions](work.md#the-project-sandbox); chats and Workbench runs in the project are not sandboxed. A session in a folder inside the project, or in a Git work copy of it, is sandboxed too. When it is on, Eva starts each Work session's coding tool inside the operating system's sandbox:

- **Linux (`bwrap`):** `/` is read-only, `/tmp` is private, and only the project folder and the coding tool's own working folders (for omp, `~/.omp/agent` and its run, log and cache folders) are writable. Empty mounts hide `~/.ssh`, `~/.aws`, `~/.gnupg` and Eva's own private folders: Eva's data folder (`EVA_HOME`, by default `~/.eva-runtime`, with `secrets.env`, `eva.db` and the `eva.sock` control socket), `~/.eva`, `~/.workbench-cli` and `~/.config/eva-gates`.
- **macOS (`sandbox-exec`):** a Seatbelt profile allows writes only to the project folder, temporary folders and the coding tool's own working folders, and refuses reading, writing and socket connections in the same hidden folders.
- **The network stays open**, because the models need it.
- **Fail-closed:** if Sandbox is on and the computer has no supported backend (including native Windows, where neither `bwrap` nor `sandbox-exec` exists), Eva refuses to start the session (`409 sandbox_unavailable`) rather than running it unsandboxed.

Toggle it with the gear beside the project in **Work**, in **Projects**, or from the command line:

```sh
eva project add ~/code/web-app --sandbox
eva project sandbox web-app on
eva project sandbox web-app off
```

## Switching off and removing

- **Switch off** keeps the project and its chats but folds them away under **Switched off (n)** at the bottom of the history. The web interface does not offer it for new chats, but a chat can still be moved into it. **Switch on** brings it back. While it is switched off, runs do not start in its folder.
- **Remove** forgets the project. **The folder is never touched**, and its chats are kept; they appear with your regular chats.

In the web interface, use the **⋯** button next to a project's name. On the command line:

```sh
eva project list
eva project hide "Shared docs"     # switch off
eva project show "Shared docs"     # switch on
eva project remove "Shared docs"
```

A project can be named by its name (any letter case) or its id (`p_…`).

## Chat history in the web interface

- One group per project, with its name, its folder (shortened in the middle when long), and how many chats it has. Groups fold and unfold; the browser remembers which ones you folded.
- A starred chat appears once under **Pinned**. Regular chats come next. Unpinned project chats appear under **Projects**.
- Groups are ordered by their newest chat. Projects never used come after.
- **Switched off (n)** is folded at the bottom.
- The **+** button next to a project starts a new chat in it. **New chat** starts in the project you are looking at; the line above the empty chat lets you pick another project or none.
- Above a chat, its project's name shows; choose it to see the folder the chat works in. **Rename or move** renames the chat or moves it to another project.
- With more than eight chats, a **Find a chat** field filters the history by title.
- The list shows the newest 500 chats.

## For app builders

Routes, fields, and errors are in [Newer daemon API routes](api-newer.md#projects). Apps check for the `projects` feature in `GET /api/health` before showing any of this.
