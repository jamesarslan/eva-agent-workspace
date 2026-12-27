# Architecture

Eva is organized as a single Rust workspace of small crates, each with one job. Code that touches the machine (commands, files, ports, network) sits behind traits so tests can inject fakes without touching a real install.

## Crates and chat turn flow

```mermaid
flowchart TD
    subgraph Interfaces
        CLI["eva (eva-cli)"]
        WEB["Browser / Phone UI (eva-web)"]
        APP["Eva app on a Mac (eva-app)"]
        WB["wb (workbench-cli)"]
    end

    subgraph Daemon["Background service (eva-daemon / eva-d)"]
        API["HTTP API + /app/ + eva.sock"]
        ROUTER["Model Router (eva-router)"]
        TURNS["Harness Turns (eva-turns)"]
        DB["SQLite (eva.db)"]
        LOCAL["Local JSON shapes (eva-local)"]
    end

    subgraph Harness["Harness and Tools"]
        LOOP["Agent Loop (eva-harness)"]
        WEBTOOLS["Web Reading (eva-webtools)"]
        VERTEX["Vertex Client (eva-model-vertex)"]
        OWNAPI["Anthropic and OpenAI Client (eva-model-api)"]
    end

    subgraph LocalInspection["Machine, Model, and Pack Setup"]
        DOC["eva-doctor"]
        HW["eva-hardware"]
        CAT["eva-catalog"]
        REC["eva-recommend"]
        ENG["eva-engines"]
        EP["eva-endpoints"]
        PACKS["eva-packs"]
    end

    subgraph Integrations["Machines, Plugins, Kits, History"]
        MACH["eva-machines (OpenSSH)"]
        PLUG["eva-plugins (OS Vault)"]
        MCP["eva-mcp (MCP Client)"]
        KITS["eva-kits"]
        SESS["eva-sessions"]
    end

    subgraph Backends["Model Backends"]
        OAI["OpenAI-compatible server (local or remote)"]
        VTX["Google Vertex AI (gcloud ADC)"]
        CLIB["Vendor CLI subprocess"]
    end

    WEB --> API
    API --> ROUTER
    API --> TURNS
    API --> DB
    API --> LOCAL
    TURNS --> LOOP
    TURNS --> ROUTER
    ROUTER --> OAI
    ROUTER --> VTX
    ROUTER --> CLIB

    CLI --> LOOP
    CLI --> LocalInspection
    CLI --> Integrations
    LOOP --> WEBTOOLS
    LOOP --> OAI
    LOOP --> VERTEX
    LOOP --> OWNAPI
    VERTEX --> VTX
    PLUG --> MCP

    LOCAL --> LocalInspection
    LOCAL --> Integrations
    WB --> API
```

## How a chat turn flows today

There are two chat turn paths:

1. **Daemon and web UI (`eva-d`)**:
   - The browser sends a message to `eva-d`'s HTTP API (with `Authorization: Bearer <token>` when `EVA_API_BEARER_TOKEN` is set).
   - `eva-daemon` stores the user message in `<EVA_HOME>/eva.db`.
   - When `chat_engine = "harness"` is set (written by `eva setup` on new installs, or set globally/per agent in `eva.toml`), `eva-daemon` runs the turn through `eva-turns` and `eva-harness`, enforcing each agent's capability level, inline approval cards for commands and unapproved plugin tools, read-only backup lanes, starter-kit skills (`eva-kits`), saved MCP plugins (`eva-plugins` / `eva-mcp`), and web reading (`eva-webtools`).
   - When `chat_engine = "classic"` (or omitted from an older `eva.toml`), `eva-daemon` calls `eva-router` directly across matching `[[lanes]]` in order (`openai`, `vertex`, or `cli`) and saves the reply in `eva.db`.
2. **Terminal harness (`eva`, `eva chat` and `eva run`)**. With `--agent` or `--thread`, `eva chat` uses the first path: it sends each message to the running `eva-d` and shows the same stream as the web interface.
   - `eva` draws the screen first. The folder, the model, the chats and the colours of the terminal are looked up on threads behind it (`crates/eva-cli/src/front`).
   - `eva-cli` opens a session in `eva-harness` scoped to the chosen `--workspace` folder, with `eva-webtools` enabled unless `--no-web` is passed, and the saved MCP plugins that are shared with Eva attached unless `--no-plugins` is passed.
   - `eva-harness` sizes instructions and tools to the model's context window and runs the loop against a local OpenAI-compatible server (found via `eva-endpoints` or `--server`), Google Vertex AI (`eva-model-vertex`), or Anthropic or OpenAI with a key (`eva-model-api`), prompting for approval before file edits, shell commands, or unapproved plugin tools unless allowed.

## Supporting crates

- `eva-setup` implements first-time setup, per-user start-up unit registration, side-by-side install detection, and removal plans used by `eva setup` and `eva service`.
- `eva-app` is the Mac app: one window with the web interface, one more for the Eva of each other computer, the menu-bar item, notifications and the first start. What can be decided without a screen is in its library; the calls to macOS are in the program. One file of it, `src/mac/ears.swift`, is Swift, because Apple offers the speech engine of macOS 26 to nothing else. `build.rs` compiles it with the tools of Apple, and without them the app gets the older engine. On other systems it builds to a program that says one sentence.
- `eva-notify` shows desktop notifications, and `eva-permissions` reads and asks for the permissions of this computer.
- `eva-packs` coordinates `eva-engines`, `eva-catalog`, `eva-recommend`, `eva-hardware`, `eva-kits`, and `eva-plugins` to plan, fetch, resume, and remove the five optional use-case packs.
- `eva-mcp` and `eva-plugins` implement MCP server connections (`stdio` and Streamable HTTP), OS vault secret storage, and per-account `allowed_tools`, wired into `eva plugins`, `eva chat` / `eva run`, and `eva-daemon` harness chat turns.
- `eva-voice` turns speech into words for the message box: it decides which part of a recording is written down when, talks to the speech servers, spells known names right, and names the pinned files of the setup. `eva-daemon` has the routes and starts Eva's own speech servers. See [What writes down your speech](voice-engines.md).
- `eva-ears` is a small speech server for English, on a Mac with Apple's own chip only. It loads the library of transcribe.cpp at run time and answers like `whisper-server`. It is a program of its own because that library is signed by other people: `eva-d` never loads foreign code. All unsafe code for it is in its `src/library.rs`.
- `eva-evals` holds a repeatable set of small tasks for measuring how well Eva's harness works with a given model. See [Measuring the harness](measuring.md).
- `xtask` builds and verifies deterministic release bundles (`dist`, `dist --check`, `sizes`) and the Mac app with its disk image (`mac-app`).

## How speech becomes words

1. The page records and sends a piece of sound each 300 ms to `POST /api/voice/takes/{id}/sound`. The answer comes at once, with the words so far. No request waits for the speech engine.
2. Each recording has one thread in `eva-d`. It asks the take what to write down next (`eva_voice::take`, which starts nothing and knows no clock of its own) and gives that sound to the engine, one request at a time.
3. While the person speaks, a look at the newest sound (12 seconds at most), about once a second and at once at a pause, gives words that may still change, as long as the engine answers within a second. At a pause the words stay and their sound is dropped.
4. At the end, a look that is still running is stopped by closing its connection, and only the last piece is written down.

The engine is found again for each recording: the server at `[recordings] speech_url`, then Eva's own `eva-ears` for English and `whisper-server` for the rest, then `whisper-cli`. With several languages `whisper-server` says which one is spoken.

## How the Mac app and the service work together

`eva-d` does the work and the app shows it. The app is found through its program's path, which it writes to `<EVA_HOME>/run/app`, or in the Applications folders. `eva-d` uses it only when nobody else on the computer can change that program. It starts the program with one word (`notify`, `permissions`, `ask-notifications` or `ask`), writes one JSON object to its standard input and reads one line back. Titles, texts and links are never command-line arguments.

A trial on macOS 27 with an ad-hoc signed app showed:

- **Posting**: a notification that another process asks for appears under the app's name, whether the app is running or closed. It also worked for a process that the app had not started. macOS refused it for an app in a temporary folder, so the app has to be in a place where macOS registers apps.
- **Whose permission it is**: what `eva-d` does counts to the app when the app started it, and to the terminal when a terminal did. An `eva-d` that launchd starts should count to itself; that was not tried. The Computer Use helper is an app of its own with its own signature, so Accessibility and Screen Recording belong to **DSH Computer Use**, whoever starts it.

A click on a notification goes to the app, which macOS starts first when it is closed. The app then opens the link, but only when it is a page of its own Eva. The app is written for both cases; the trial posted notifications and did not include a click by a person.

The window gets its sign-in from `secrets.env` through a script that runs only on Eva's own address, before the page loads. The token is in no address and no log.

The question before Computer Use is an alert of the app. Its answer means yes only with a value that `eva-d` made for this one question. **Deny** is the button for Return. Closing, 40 seconds without an answer and every error mean no.

## All crates and folders

The [Cargo workspace](../Cargo.toml) builds `eva` (the command line), `eva-d` (the service and the web interface), `wb` (Workbench), `eva-evals` (measuring agents) and, for a Mac, `eva-ears` (English speech).

| Path | Role |
| --- | --- |
| `crates/eva-app` | The Eva app for the Mac: window, menu bar, notifications and first start. |
| `crates/eva-agent` | One conversation with Eva in one folder: what the terminal and the running Eva share. |
| `crates/eva-acp` | Speaks the Agent Client Protocol with a coding agent such as GitHub Copilot or OpenCode. |
| `crates/eva-approvals` | Reads what an agent asks to do and says why a person must decide. |
| `crates/eva-catalog` | Built-in model catalog and model file inspection. |
| `crates/eva-cli` | The `eva` command-line client. |
| `crates/eva-context` | Compact excerpts for long tool turns. |
| `crates/eva-control` | Live settings shared by `eva` and `wb`. |
| `crates/eva-daemon` | The `eva-d` service, API, Chat, Work, routines and runs. |
| `crates/eva-doctor` | Environment checks and suggested fixes. |
| `crates/eva-ears` | Speech server for English on a Mac, with the library of transcribe.cpp. |
| `crates/eva-endpoints` | Model server discovery and connection checks. |
| `crates/eva-engines` | Local model engine selection, downloads and installation. |
| `crates/eva-evals` | Repeatable tasks for evaluating the agent and model. |
| `crates/eva-factory` | Project recipes, approval levels, limits and worker selection. |
| `crates/eva-files` | What a file is, limits for files in a message, and the text of documents. |
| `crates/eva-hardware` | CPU, memory and GPU detection. |
| `crates/eva-harness` | Agent loop, tools, questions, checklists and session records. |
| `crates/eva-judge` | Asks a small second model whether a step serves the request. |
| `crates/eva-kits` | Project starters, FreeHand skills and slash commands. |
| `crates/eva-local` | Shared local API response types. |
| `crates/eva-lookaround` | Read-only project inspection and suggested checks. |
| `crates/eva-machines` | SSH identities, key exchange reports and port forwarding. |
| `crates/eva-mcp` | MCP client and server. |
| `crates/eva-model-api` | Claude and GPT models with an API key, through Anthropic’s Messages API and OpenAI’s Responses API. |
| `crates/eva-model-codex` | Models of a ChatGPT plan through the vendor’s `codex` program and its sign-in. |
| `crates/eva-model-vertex` | Gemini on Vertex AI using the vendor’s `gcloud` sign-in. |
| `crates/eva-notify` | Desktop notifications. |
| `crates/eva-packs` | Optional packs and hardware-aware installation plans. |
| `crates/eva-pair` | One-time sign-in codes and pairing links. |
| `crates/eva-permissions` | The permissions of this computer: their state and how to ask for them. |
| `crates/eva-plugins` | Plugin catalog, accounts, secrets and tool permissions. |
| `crates/eva-recall` | Ranking for saved notes and earlier answers. |
| `crates/eva-recommend` | Local model suggestions for a given computer. |
| `crates/eva-router` | Model selection and fallback order. |
| `crates/eva-sessions` | Read-only access to earlier agent sessions and exported chats. |
| `crates/eva-setup` | Setup, startup registration, side-by-side installs and removal. |
| `crates/eva-signin-openai` | Eva’s own “Sign in with ChatGPT”: register, sign in, renew and sign out. |
| `crates/eva-templates` | Chat starters, Work recipes and factory jobs. |
| `crates/eva-terminal` | Interactive terminal sessions, connection tickets and audit events. |
| `crates/eva-tui` | Line editor, Markdown and pickers for the terminal. |
| `crates/eva-trust` | Which programs a folder brings, and whether a person trusts them. |
| `crates/eva-turns` | One agent turn with model fallback and read-only limits. |
| `crates/eva-video` | Length, cuts, smaller copies, pictures and sound of video files. |
| `crates/eva-voice` | Speech for the message box: the shapes of its routes and the engines that write it down. |
| `crates/eva-web` | Embedded web interface and preview server. |
| `crates/eva-webtools` | Web page reading and web search. |
| `crates/eva-worklevel` | Computer-wide safety level and change history. |
| `crates/wb` | Workbench runner, watcher, scanner and terminal interface. |
| `crates/xtask` | Release bundles and the Mac disk image. |
| `dist-notes/` | Installer scripts and instructions shipped with the binaries. |
| `deploy/` | Container, service and packaging files. |
| `.github/` | CI, release and Pages workflows, issue and pull request templates. |
| `docs/` | Documentation and screenshots. |
| `gates/` | Repository checks. |
| `site/` | Project site published with GitHub Pages. |

## How changes are checked

Run `gates/run.sh` before you submit a change and look for `GATES PASSED`. The script builds the workspace, runs the tests in folders of their own, scans for secrets and checks for private names when a list of them exists on your computer. On GitHub the same runs on Linux, macOS and Windows, together with a release bundle for Linux.

[AGENTS.md](../AGENTS.md) has the working rules, and [Feature parity](parity.md) names the tests behind each ability.
