# Architecture

Eva is organized as a single Rust workspace of small crates, each with one job. Code that touches the machine (commands, files, ports, network) sits behind traits so tests can inject fakes without touching a real install.

## Crates and chat turn flow

```mermaid
flowchart TD
    subgraph Interfaces
        CLI["eva (eva-cli)"]
        WEB["Browser / Phone UI (eva-web)"]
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
2. **Terminal harness (`eva chat` and `eva run`)**:
   - `eva-cli` opens a session in `eva-harness` scoped to the chosen `--workspace` folder, with `eva-webtools` enabled unless `--no-web` is passed, and optional saved MCP plugins attached via `--plugin` or `--plugins`.
   - `eva-harness` sizes instructions and tools to the model's context window and runs the loop against either a local OpenAI-compatible server (found via `eva-endpoints` or `--server`) or Google Vertex AI (`eva-model-vertex`), prompting for approval before file edits, shell commands, or unapproved plugin tools unless allowed.

## Supporting crates

- `eva-setup` implements first-time setup, per-user start-up unit registration, side-by-side install detection, and removal plans used by `eva setup` and `eva service`.
- `eva-packs` coordinates `eva-engines`, `eva-catalog`, `eva-recommend`, `eva-hardware`, `eva-kits`, and `eva-plugins` to plan, fetch, resume, and remove the five optional use-case packs.
- `eva-mcp` and `eva-plugins` implement MCP server connections (`stdio` and Streamable HTTP), OS vault secret storage, and per-account `allowed_tools`, wired into `eva plugins`, `eva chat` / `eva run`, and `eva-daemon` harness chat turns.
- `eva-evals` holds a repeatable set of small tasks for measuring how well Eva's harness works with a given model. See [Measuring the harness](measuring.md).
- `xtask` builds and verifies deterministic release bundles (`dist`, `dist --check`, `sizes`).
