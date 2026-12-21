# Newer Daemon API Routes and Feature Flags

This page lists the daemon routes for the safety level, code factories, looking at a folder, the unified routines list, projects, phone pairing, the model order, the run route, harness and FreeHand settings, interactive questions, safe artifacts, Web Terminal, the Eva MCP server, plugin account management, session-scoped tool approvals, and the feature flags apps read at start.

Every route below except `GET /api/health` and `POST /api/pair/claim` requires the sign-in bearer token (`Authorization: Bearer <token>`) and enforces Cloudflare Zero Trust Access when configured.

---

## Feature flags (`GET /api/health`)

Apps read `features` from `GET /api/health` at start to see what this daemon supports.

An authenticated loopback daemon started by `eva try` also returns a top-level `"trial": true`. The browser uses it to show the trial file instructions and keep sign-in in page memory. Regular installations omit this field. The trial requires the same bearer authentication as a regular setup.

Request:

```http
GET /api/health HTTP/1.1
```

Response (`200 OK`):

```json
{
  "service": "eva-d",
  "version": "0.24.1",
  "status": "ok",
  "features": [
    "chat_stream",
    "bearer_auth",
    "approvals_list",
    "today",
    "turn_activity",
    "recordings",
    "approval_execution",
    "routine_runs",
    "connectors",
    "runs",
    "run_route",
    "factories",
    "look",
    "custom_routines",
    "plugins",
    "packs",
    "machines",
    "models",
    "templates",
    "personal_templates",
    "sessions",
    "custom_mcp",
    "makers",
    "projects",
    "work_level",
    "phone_pairing",
    "model_order",
    "run_route_first_pick",
    "run_start",
    "run_reply",
    "run_approval_changes",
    "freehand",
    "questions",
    "terminal",
    "mcp_server",
    "plugin_crud",
    "plugin_sharing_batch",
    "plugin_project_access",
    "session_tool_allows",
    "work_sessions",
    "omp_work_plugins",
    "model_connections",
    "chat_stop",
    "freehand_connection_switch",
    "freehand_callback_relay",
    "proofs"
  ],
  "templates": true,
  "sessions": true,
  "custom_mcp": true,
  "makers": true
}
```

Newer feature flags:

- `factories` — code factory routes under `/api/local/factories`.
- `look` — read-only folder inspection at `GET /api/local/look`.
- `custom_routines` — routines made from plain words. Included only when `[routines] custom_enabled = true` (on by default).
- `plugins` — plugin routes under `/api/local/plugins`.
- `packs` — pack routes under `/api/local/packs`.
- `machines` — other computers under `/api/local/machines`.
- `models` — local and configured models under `/api/local/models`.
- `templates` — template gallery routes under `/api/local/templates` (also advertised as `"templates": true` at the top level of `GET /api/health`).
- `personal_templates` — [save, duplicate, edit or remove a personal template](#personal-templates).
- `sessions` — coding session routes under `/api/local/sessions` (also advertised as `"sessions": true` at the top level of `GET /api/health`).
- `custom_mcp` — custom MCP server registry and sandbox validation routes under `/api/local/mcp-servers` (also advertised as `"custom_mcp": true` at the top level of `GET /api/health`).
- `projects` — projects (folders that chats belong to) under `/api/local/projects`, the folder picker at `GET /api/local/folders`, `project_id` on chats, and `PATCH /api/dots/{id}/threads/{thread_id}`. See [Projects](#projects).
- `makers` — Stage 7 built-in Skill Maker and MCP Maker routes under `/api/local/makers` (also advertised as `"makers": true` at the top level of `GET /api/health`).
- `phone_pairing` — connecting the iPhone app with a one-time code: `/api/local/phone/pair`, `/api/local/phone/addresses` and the token-free `POST /api/pair/claim`. See [Phone pairing](#phone-pairing). An app that does not find it tells the user this Eva is too old.
- `run_route` — who does the work for new runs at `GET`/`PUT /api/workbench/route`. See [Run route](#run-route).
- `run_route_first_pick` — `PUT /api/workbench/route` also accepts `default_profile` (Eva's first pick), and `GET` answers `default_profile_source` and `can_set_default_profile`. See [Run route](#run-route).
- `run_start` — `GET /api/workbench/route` answers `run_folders` and `run_profile`, and `POST /api/wb/launch` holds a run to those folders. An app shows a "new run" form only when it finds this flag. See [Starting a run](#starting-a-run).
- `run_reply` — answering a run that waits at `POST /api/runs/{id}/reply`, and `plan` on `GET /api/runs/{id}`. See [Replying to a run](#replying-to-a-run).
- `run_approval_changes` — a chat's approval card for starting a run names the folder and agent it would use (`run` in `action_payload_json`), and `POST /api/approvals/{id}/decide` takes a changed folder and agent as `overrides`. See [Approving a run with another folder or agent](#approving-a-run-with-another-folder-or-agent).
- `model_order` — the order of the models Eva uses for chat, changeable while she runs, at `GET`/`PUT`/`DELETE /api/models/order`. See [Model order](#model-order).
- `work_level` — the computer's safety level at `GET`/`PUT /api/local/work-level`, `effective_level` on factories, and `409 above_work_level` refusals.
- `freehand` — live chat harness/mode switching, connected agent probing, Workbench run options, and FreeHand battery installation at `GET`/`PUT /api/settings/harness` and `POST /api/local/freehand/install-batteries`. See [Harness and FreeHand settings](#harness-and-freehand-settings).
- `questions` — structured clarifying question prompts in Web Chat at `GET /api/questions` and `POST /api/questions/{id}/answer`. See [Interactive questions](#interactive-questions).
- `terminal` — interactive pure-Rust PTY Web Terminal REST and WebSocket routes at `/api/local/terminal/*` and `GET /ws/terminal/{id}`. See [Web Terminal](#web-terminal).
- `mcp_server` — authenticated Streamable HTTP MCP server at `POST /api/local/mcp`. See [Eva MCP server](#eva-mcp-server).
- `plugin_crud` — inline plugin account creation, editing, deletion, readiness testing, and per-tool allowlist routes under `/api/local/plugins/*`. See [Plugin account management](#plugin-account-management).
- `plugin_sharing_batch` and `plugin_project_access` — update [tool sharing and saved project access](#plugin-account-management) for a plugin account.
- `omp_work_plugins` — select [plugin tools for one OMP Work session](#plugin-tools-in-omp-work).
- `session_tool_allows` — thread-scoped **Allow for this chat** approvals (`allow_session: true` on `POST /api/approvals/{id}/decide`) and `GET`/`DELETE /api/dots/{dot_id}/session-allows`. See [Session-scoped tool approvals](#session-scoped-tool-approvals).

- `native_project_tools`, `native_project_access` and `native_work_tools` cover Native project actions, permission review and tool-enabled Work.
- `native_agent_routes`, `agent_suggestions`, `device_readiness` and `vertex_accounts` cover reviewed backup and worker models, drafts, permission checks and Google Cloud accounts. See [Agent workspaces](#agent-workspaces).

---

## Agent workspaces

See the [desktop guide](agent-workspaces.md) for user workflows, supported agents and limitations. The authenticated app reads `GET /api/agents` for the agent roster, current revisions, display options and registered machines. `GET /api/market` returns the built-in and locally installed skill catalog and kits. Neither read starts a browser, installs a skill or opens an SSH connection.

The following POST routes are for the local desktop. They check the signed-in user and require a direct loopback connection with a matching local Host and Origin, `Sec-Fetch-Site: same-origin` and `X-Eva-Agent: active`. Forwarded and mobile requests are refused. Send JSON and keep the data local. Use the planner for integrations that only need to propose a job.

| POST path | Purpose |
| --- | --- |
| `/api/agents` | Create or save a profile. Supply `name`, `role`, `instructions`, `read_only`, `archived` and `options`. Send the current `id` and `revision` when editing. A save replaces the options, invalidates the old screen and can pause routines. Full access requires explicit confirmation. Omit `memory` to preserve the notebook. |
| `/api/agents/{id}/memory` | Read the revision and private notebook. A profile save can include `memory.preferences` and `memory.facts` with limits of 1,375 and 2,200 characters. |
| `/api/agents/{id}/history` | Search with `project` and `query` or read a matching `message`. This is a local review. A model's opt-in history tool has a separate, smaller result limit. |
| `/api/agents/{id}/suggestions` | Use `op: list` or `op: dismiss` with `ids`. Accepting a proposal goes through the existing editor, skill installer or Work review. Listing a proposal never applies it. |
| `/api/agents/usage` | Request `days` of 7, 30 or 90 and optionally `agent`. Daily UTC counts cover measured Native requests and skill reads. A missing provider usage report does not imply free tokens. |
| `/api/agents/project-files` | List a registered `project` and optional `path` array of directory names, or preview a `file` there. This is read-only. Links, protected names and unsupported previews are skipped or rejected. |
| `/api/agents/readiness` | `op` is `status`, `screen`, `read` or `write`. Supply the registered `project` for either project check. Only `write` with `confirmed: true` tries a temporary file there. |
| `/api/agents/vertex` | Use `action` of `status`, `check`, `save` or `remove`. Check verifies the existing Google sign-in. Save takes a `target` with project, location, model and effort. Remove uses the saved `id`. No OAuth codes or keys belong in these requests. |
| `/api/market` | `op` supports `browse`, `search`, `review`, `paste`, `inspect`, `install`, `health` and `remove`. Installation requires a current review token, digest and acknowledgement. Removal checks the digest and assignment stamp. The installer accepts documents only. |
| `/api/agents/screen-setup` | `op: check` inspects a registered SSH target. A confirmed `install` rechecks the target, platform, version and previous helper before updating the separate on-demand helper. |
| `/api/agents/{id}/screen` | `op` supports `status`, `start`, `frame`, `input`, `grant`, `take` and `stop`. Use the current revision, session and thread as applicable. Supply the previous `frame_id` to skip retransmitting identical pixels. Taking control revokes the chat grant. |
| `/api/local/watch/remote` | Supply a saved SSH `target`, a `folder` below the remote home and an `action`. Start with `op: list`. `preview` and `presets` check the folder key. `start`, `send` and `interrupt` require explicit confirmation and a current stamp. The helper accepts structured operations only. |

For a direct Native Chat, `X-Eva-Agent-Revision` pins the profile. The desktop can request `X-Eva-Project-Access` of `ask`, `smart` or `full` within the saved policy. Only a reviewed request with the current primary model and `X-Eva-Agent-Routing: reviewed` can use its saved alternates. A stale selection needs fresh review. Existing messages keep their saved destination.

On `POST /api/local/work-sessions`, `native_tools: true` opts a compatible Native session into project tools. A reviewed local plan uses one `session_only` launch per job with an `assignment` containing a unique `ticket` and, for a named role, `agent_id` and `revision`. Retain the same ticket across a retry to avoid duplicate launches. The `eva_work_plan` MCP tool returns a draft for Chat. It cannot grant permissions or call the launcher.

## Today

The `today` feature advertises two read-only views. Use the same authentication and access checks as the other protected routes. Successful responses have `Cache-Control: no-store`. Keep them private. Even summary fields can identify a project.

### `GET /api/today`

| Key | Contents |
| --- | --- |
| `pending` | Count of pending approval cards across all pages. |
| `approval_threads` | Tool approvals grouped by `dot_id` and `thread_id` with a `count`. These cards are part of `pending` and must be reviewed in the matching conversation. |
| `question_threads` | Outstanding chat questions grouped by `dot_id` and `thread_id`, with a `count` of questions. |
| `sessions` | Up to 50 Work sessions with `id`, `status`, `live`, `project_name` and `harness`. Newer snapshots include `updated_at`. |
| `needs_you` | Work requests with `session_id` and `kind` (question or approval). Optional `harness` and `created_at` identify the worker and request time even outside the first 50 sessions. |
| `runs`, `runs_age_seconds` | Cached local jobs with `id`, `state` and `stage`, plus the age of the check in seconds when known. Optional `status` distinguishes `queued`, `paused`, `needs_input`, `awaiting_approval` and `blocked`. Known worker names and update times appear as `harness` and `updated_at`. A failed, missing or older-than-90-second check makes `runs` null. |
| `custom_routines_enabled` | Whether the daemon allows custom routines. |

This request reads the current state without preparing approval plans, running Git or starting a worker. A waiting run can have an approval card. Do not sum those counts.

### `GET /api/today/details`

Fetch this when displaying checks or schedules. The object contains `custom_routines_enabled` and two lists.

- `proofs` holds up to 20 recent summaries with `id`, `status`, `candidate_sha`, `stage` and `created_at`.
- `routines` includes `id`, `name`, `enabled`, `next_run_at` and the last run's `outcome` when available. `last_run` can be null. Disabled custom routines return a null list.

Both routes use null for an unavailable source and an empty array for a successful read with no rows. A failed background read of the whole response returns HTTP 503. Neither route returns prompt text, proof bodies or command output. See [Today](today.md) and [the CLI](commands.md#eva-today).

## Safety level

How much Eva may do on this computer without asking: `safe` (the default), `balanced` or `turbo`. See [the safety level](safety.md#the-safety-level) for what each level means. The daemon reads the level fresh from `<EVA_HOME>/work-level.json` on every request.

### `GET /api/local/work-level`

Request:

```http
GET /api/local/work-level HTTP/1.1
Authorization: Bearer <token>
```

Response (`200 OK`):

```json
{
  "level": "balanced",
  "set_at": "2026-12-04T21:14:03Z",
  "set_from": "computer",
  "levels": [
    {
      "id": "safe",
      "title": "Safe",
      "tagline": "Eva asks first.",
      "summary": "Workers plan, then wait for your go-ahead. They may read and edit files inside the project's own work copy, and run only the project's own checks. Nothing is deleted, pushed, installed or sent anywhere without your approval.",
      "without_asking": ["Read and edit files inside the project's work copy", "Run the project's own checks"],
      "asks_first": ["Starting the work: the plan waits for your go-ahead", "Any other command", "Deleting, pushing, installing", "Changing protected files"],
      "factory_levels": ["guarded"],
      "limits": ["Workers that cannot be held to these rules are refused at this level.", "Eva has no operating-system jail: a worker runs as your user account."]
    },
    { "id": "balanced", "title": "Balanced", "tagline": "Eva works, and stops at risky steps.", "summary": "…", "without_asking": ["…"], "asks_first": ["…"], "factory_levels": ["guarded", "assisted"], "limits": ["…"] },
    { "id": "turbo", "title": "Turbo", "tagline": "Workers can change or delete files without asking.", "summary": "…", "without_asking": ["…"], "asks_first": [], "factory_levels": ["guarded", "assisted", "autonomous"], "limits": ["…"] }
  ],
  "raise_commands": { "turbo": "eva level turbo" },
  "history": [
    { "at": "2026-12-04T21:14:03Z", "from": "safe", "to": "balanced", "set_from": "computer" }
  ]
}
```

- `set_from`: `"setup"` (`eva setup`), `"computer"` (`eva level`) or `"app"` (lowered over HTTP).
- `set_at` and `set_from` are `null` when the level was never set; then `level` is `"safe"`.
- `history`: newest first, at most 20.
- `raise_commands` holds only the levels above the current one: the command to run at the computer.
- `limits` (in each level) says plainly what the level cannot promise.

### `PUT /api/local/work-level`

Keep or lower the level. Raising is only possible at the computer.

Request:

```http
PUT /api/local/work-level HTTP/1.1
Authorization: Bearer <token>
Content-Type: application/json

{ "level": "safe" }
```

- Same or lower level: `200 OK` with the `GET` body. A lower level is recorded in the history with `"set_from": "app"`.
- Higher level: `403 Forbidden`:

  ```json
  {
    "error": "A higher level can only be switched on at the computer Eva runs on. Run: eva level turbo",
    "code": "raise_on_computer",
    "command": "eva level turbo"
  }
  ```

- Unknown or missing level: `400 Bad Request` with `"code": "unknown_level"`.

### Refusals caused by the level

Routes that would go above the level answer `409 Conflict`:

```json
{
  "error": "An Autonomous factory needs the Turbo level, but this computer is at the Safe level. A higher level can only be switched on at the computer Eva runs on: eva level turbo",
  "code": "above_work_level",
  "work_level": "safe",
  "needs": "turbo",
  "command": "eva level turbo"
}
```

- `POST /api/local/factories/prepare` and `POST /api/local/factories/confirm` with a factory level above the ceiling (confirm checks again, in case the level was lowered in between).
- `PUT /api/local/factories/{name}/level` with a factory level above the ceiling.
- `PUT /api/dots` changing an agent's capability to `worktree_write` or `orchestrator` at Safe (an unchanged capability is never refused).
- `POST /api/wb/swarm` at Safe.

The terminal's `eva chat --allow` / `eva run --allow` choices are checked by the `eva` command itself (there is no HTTP route for them): `files` needs Balanced and `all` needs Turbo.

---

## Look at a folder

### `GET /api/local/look?folder=<path>`

Read-only survey of a folder on this computer. Never runs folder scripts, never follows symlinks, and reports secret-looking files by path only.

Request:

```http
GET /api/local/look?folder=/home/user/demo-repo HTTP/1.1
Authorization: Bearer <token>
```

Response (`200 OK`):

```json
{
  "schema_version": 1,
  "folder": "/home/user/demo-repo",
  "languages": [
    { "name": "Rust", "files": 12, "bytes": 48210 }
  ],
  "build_tools": [
    { "name": "Cargo", "file": "Cargo.toml", "certainty": "found" }
  ],
  "ci_files": [],
  "agent_rules": [
    { "path": "AGENTS.md", "tool": "Generic", "bytes": 1420 }
  ],
  "size": {
    "files": 18,
    "bytes": 62400,
    "largest": []
  },
  "git": {
    "is_repo": true,
    "branch": "main",
    "dirty": false,
    "remote_host": "example.com"
  },
  "risks": [
    {
      "kind": "secret_file",
      "summary": "File name looks like a secret: .env",
      "evidence": [".env"]
    }
  ],
  "limits": [],
  "proposed_check": {
    "commands": [
      { "command": "cargo test", "source": "Cargo.toml", "certainty": "guessed" }
    ]
  }
}
```

---

## Code factories

### `GET /api/local/factories`

List saved code factories on this computer. Never returns secrets.

`effective_level` is the level a factory really runs at on this computer: never above the safety level. When it is lower than the saved `level`, `level_note` says so in one sentence, for example `Saved as Autonomous but runs as Guarded because this computer is at the Safe level.` Factories listed from another computer carry their saved level as `effective_level` (that computer's own safety level decides there).

Request:

```http
GET /api/local/factories HTTP/1.1
Authorization: Bearer <token>
```

Response (`200 OK`):

```json
{
  "factories": [
    {
      "name": "demo-app",
      "folder": "/home/user/demo-repo",
      "level": "guarded",
      "effective_level": "guarded",
      "autonomous": false,
      "worker": "auto",
      "checks": ["cargo test"],
      "checks_proven": true,
      "deliver": { "mode": "branch", "merge_to_main": false },
      "limits": {}
    }
  ]
}
```

---

### `GET /api/local/factories/{name}`

Read a saved recipe and its Eva-owned state. This owner-only response also includes a recipe revision and summaries of active factory runs. Treat the response as private. It can contain task text and is served with `Cache-Control: no-store`.

Request:

```http
GET /api/local/factories/demo-app HTTP/1.1
Authorization: Bearer <token>
```

Response (`200 OK`):

```json
{
  "recipe": {
    "version": 1,
    "name": "demo-app",
    "folder": "/home/user/demo-repo",
    "checks": ["cargo test"],
    "worker": "auto",
    "level": "guarded",
    "repair_passes": 1,
    "deliver": { "mode": "branch", "merge_to_main": false },
    "limits": {},
    "plugins": [],
    "kits": [],
    "stages": { "critic": false, "reviewers": false, "negative_test": false },
    "protected_paths": ["tests/**", "Cargo.toml", "Cargo.lock"]
  },
  "state": {
    "checks_proven": true,
    "keep_in_folder": false
  },
  "autonomous": false,
  "effective_level": "guarded",
  "recipe_revision": "4b9e8d77f9d83ebbef1802a7fdf94f92815401ad077e6448031106bd0801683f",
  "active_runs": [],
  "latest_result": {
    "id": "run-1700000000000-1",
    "status": "failed",
    "finished_at": "2023-11-14T22:15:00Z"
  }
}
```

`effective_level` and `level_note` work as in the list above. Use the returned `recipe_revision` unchanged. The 64-character lowercase SHA-256 covers the parsed recipe and computer safety level. Adding a run leaves it unchanged.

Each entry in `active_runs` has the factory record `id`, `status` of `running`, UTC `started_at`, and `task_summary` of up to 100 characters from the first line. `worker` is the configured profile at launch when recorded. These records cannot prove a process is still alive. Their IDs are separate from Workbench instance IDs. An empty list means no recorded active runs. A null or absent field means the information is unavailable.

`latest_result` gives the most recent factory command by completion time, even while other commands are active. It contains only the factory record ID, `status` (`finished` or `failed`) and UTC `finished_at`. An absent result means there is no reliable outcome to display. The record carries no Workbench ID, recipe revision, approval or proof verdict.

---

### `GET /api/local/factories/{name}/graph`

Return the ordered steps and links of a factory, identical to `eva factory show --json`, including the three guidance texts (`summary`, `why`, `risk`) on every node. The steps follow the level the factory really runs at (`effective_level`, with `level_note` when it is lower than the saved `level`). `protection_enforced` is `true` when the installed `wb` keeps protected paths (`wb run --help` lists `--protect`); the daemon asks `wb` like `eva factory show` does and remembers the answer for a minute.

Request:

```http
GET /api/local/factories/demo-app/graph HTTP/1.1
Authorization: Bearer <token>
```

Response (`200 OK`):

```json
{
  "name": "demo-app",
  "level": "guarded",
  "effective_level": "guarded",
  "autonomous": false,
  "checks_proven": true,
  "protection_enforced": true,
  "folder": "/home/user/demo-repo",
  "worker": "auto",
  "protected_paths": ["tests/**", "Cargo.toml", "Cargo.lock"],
  "nodes": [
    {
      "id": "intake",
      "kind": "intake",
      "label": "Intake",
      "summary": "Open an isolated worktree of /home/user/demo-repo.",
      "why": "Keeps every run isolated from your working checkout and loads the folder's rules before work starts.",
      "risk": "A missing rules file or dirty base state can steer the worker in the wrong direction.",
      "removable": false
    }
  ],
  "links": [
    { "from": "intake", "to": "plan" }
  ]
}
```

---

### `POST /api/local/factories/prepare` (Step 1 of creating a factory)

Validate the inputs and return the exact recipe that would be saved, the exact check commands that would be run, and a short-lived one-time `confirm_id`. Never runs any folder command.

Request:

```http
POST /api/local/factories/prepare HTTP/1.1
Authorization: Bearer <token>
Content-Type: application/json

{
  "folder": "/home/user/demo-repo",
  "name": "demo-app",
  "checks": ["cargo test"],
  "worker": "auto",
  "level": "guarded"
}
```

Response (`200 OK`):

```json
{
  "confirm_id": "550e8400-e29b-41d4-a716-446655440000",
  "expires_in_secs": 300,
  "folder": "/home/user/demo-repo",
  "recipe": {
    "version": 1,
    "name": "demo-app",
    "folder": "/home/user/demo-repo",
    "checks": ["cargo test"],
    "worker": "auto",
    "level": "guarded",
    "repair_passes": 1,
    "deliver": { "mode": "branch", "merge_to_main": false },
    "limits": {},
    "plugins": [],
    "kits": [],
    "stages": { "critic": false, "reviewers": false, "negative_test": false },
    "protected_paths": ["tests/**", "Cargo.toml", "Cargo.lock"]
  },
  "checks_to_run": ["cargo test"],
  "keep_in_folder": false,
  "trust_required": true,
  "autonomous": false
}
```

---

### `POST /api/local/factories/confirm` (Step 2 of creating a factory)

Consume the one-time `confirm_id`, record trust for the folder's exact check commands, run the baseline checks, and save the factory if every check passes. Refuses unless `"trust": true`. If `"level": "autonomous"` was prepared, `"confirm"` must repeat the factory's name.

Request:

```http
POST /api/local/factories/confirm HTTP/1.1
Authorization: Bearer <token>
Content-Type: application/json

{
  "confirm_id": "550e8400-e29b-41d4-a716-446655440000",
  "trust": true
}
```

Response (`201 Created`):

```json
{
  "recipe": { "version": 1, "name": "demo-app", "folder": "/home/user/demo-repo", "checks": ["cargo test"], "worker": "auto", "level": "guarded", "repair_passes": 1, "deliver": { "mode": "branch", "merge_to_main": false }, "limits": {}, "plugins": [], "kits": [], "stages": { "critic": false, "reviewers": false, "negative_test": false }, "protected_paths": ["tests/**", "Cargo.toml", "Cargo.lock"] },
  "state": { "checks_proven": true, "keep_in_folder": false },
  "autonomous": false
}
```

When a baseline check fails (`422 Unprocessable Entity`, factory is not saved):

```json
{
  "error": "Baseline check failed: cargo test",
  "code": "checks_failed",
  "failed_command": "cargo test",
  "output_tail": "test result: FAILED. 0 passed; 1 failed"
}
```

Other errors: `400` (`trust_required`), `404` (`confirm_not_found`, including replay of a used id), `410` (`confirm_expired`).

---

### `PUT /api/local/factories/{name}/level` (also accepts `POST`)

Change a factory's autonomy level (`guarded`, `assisted`, or `autonomous`) and optional limits or delivery settings. A level above the computer's safety level is refused with `409 above_work_level` (see [Safety level](#safety-level)). Setting `autonomous` requires proven checks, all three limits (`minutes_per_run`, `runs_at_once`, `runs_per_day`), a `wb` engine with `--merge-into` and `--protect`, and `"confirm"` repeating the factory's name. Refusals use the same sentences as `eva factory level`.

Request:

```http
PUT /api/local/factories/demo-app/level HTTP/1.1
Authorization: Bearer <token>
Content-Type: application/json

{
  "level": "autonomous",
  "minutes_per_run": 20,
  "runs_at_once": 1,
  "runs_per_day": 5,
  "confirm": "demo-app"
}
```

Response (`200 OK`):

```json
{
  "name": "demo-app",
  "level": "autonomous",
  "autonomous": true,
  "autonomous_mark": "[AUTONOMOUS]",
  "limits": {
    "minutes_per_run": 20,
    "runs_at_once": 1,
    "runs_per_day": 5
  },
  "deliver": { "mode": "branch", "merge_to_main": false },
  "repair_passes": 3
}
```

---

### `POST /api/local/factories/{name}/run`

Start a run from a task text, or return the exact `wb` command without starting it when `"dry_run": true`. Enforces the factory's `runs_at_once` and `runs_per_day` limits (`429 Too Many Requests` when reached). The run uses `effective_level` and passes `--safety <safety level>` to `wb`; at Safe a `wb` without `--safety` is refused (`400`).

Request:

```http
POST /api/local/factories/demo-app/run HTTP/1.1
Authorization: Bearer <token>
Content-Type: application/json

{
  "task": "Add a unit test for the parser",
  "dry_run": true
}
```

Response (`200 OK`, dry run):

```json
{
  "name": "demo-app",
  "level": "guarded",
  "effective_level": "guarded",
  "autonomous": false,
  "dry_run": true,
  "program": "wb",
  "args": [
    "run",
    "Add a unit test for the parser",
    "--repo",
    "/home/user/demo-repo",
    "--workflow",
    "sdlc",
    "--profile",
    "auto",
    "--mode",
    "hands-on",
    "--max-loops",
    "1",
    "--verify-cmd",
    "cargo test",
    "--safety",
    "safe"
  ],
  "command_line": "wb run 'Add a unit test for the parser' --repo /home/user/demo-repo --workflow sdlc --profile auto --mode hands-on --max-loops 1 --verify-cmd 'cargo test' --safety safe",
  "notices": []
}
```

When `"dry_run": false`, the response also includes `exit_code`, `stdout`, and `stderr`.

Pass the same optional `expected_recipe_revision` from the reviewed detail to both preview and launch. A changed recipe or safety level returns `409 recipe_changed`. Fetch the detail again and review the change before submitting. Older clients may omit the field. A dry run checks limits without reserving a slot.

The CLI and HTTP share each factory’s active records in the same Eva home. A real request for a task already marked active returns `409 task_in_progress` with `active_run_id` and a short `error`. Only leading and trailing whitespace are ignored. Other tasks can run in parallel within both limits. If Eva cannot record a worker result, inspect the existing run before trying again. A crash can leave a claim active.

---

### `GET` and `POST /api/local/factories/{name}/batch`

Local entries with `batch_supported: true` offer [reviewed task lists](factory-batches.md#local-api). Read the current revisions and status with GET. An owner may confirm a finite list for an eligible Autonomous factory, or stop that list after the current task. A competing web launch on the same folder and a request to remove the active factory return `409 batch_active`. The daemon never replays a list after restart.

---

### `DELETE /api/local/factories/{name}`

Remove a saved factory recipe from Eva. An active run prevents removal and returns `409 factory_active` with `active_run_id`. The code folder and Git branches stay untouched.

Request:

```http
DELETE /api/local/factories/demo-app HTTP/1.1
Authorization: Bearer <token>
```

Response (`200 OK`):

```json
{
  "removed": true,
  "name": "demo-app"
}
```

---

## Unified routines list

### `GET /api/routines`

Returns built-in routines and, when `[routines] custom_enabled = true`, routines made from plain words in the same `routines` array. Every row carries `"kind": "builtin"` or `"kind": "custom"` alongside all legacy fields (`id`, `title`, `enabled`, `disabled_reason`, `schedule`, `running`, `current_run`, `last_run`, `last_problem`, `next_due_at`, `can_run_now`, `activity_thread`), so older apps that ignore `kind` still render a sensible row. The separate `/api/routines/custom/*` routes remain unchanged.

Request:

```http
GET /api/routines HTTP/1.1
Authorization: Bearer <token>
```

Response (`200 OK`):

```json
{
  "routines": [
    {
      "id": "morning_brief",
      "kind": "builtin",
      "title": "Morning Brief",
      "enabled": true,
      "disabled_reason": null,
      "schedule": "daily 08:00 UTC",
      "running": false,
      "current_run": null,
      "last_run": null,
      "last_problem": null,
      "next_due_at": "2026-12-05T08:00:00Z",
      "can_run_now": true,
      "activity_thread": { "dot_id": "routines", "thread_id": "morning_brief" }
    },
    {
      "id": "cr_01example",
      "kind": "custom",
      "title": "Weekday check-in",
      "enabled": true,
      "disabled_reason": null,
      "schedule": "Weekdays at 08:30",
      "running": false,
      "current_run": null,
      "last_run": null,
      "last_problem": null,
      "next_due_at": "2026-12-07T08:30:00+00:00",
      "can_run_now": true,
      "activity_thread": { "dot_id": "eva", "thread_id": "cr_01example" },
      "custom": {
        "prompt": "Summarize open tasks",
        "agent": "eva",
        "plugins": [],
        "schedule_spec": { "kind": "weekdays", "time": "08:30" },
        "created_at": "2026-12-04T09:00:00Z",
        "updated_at": "2026-12-04T09:00:00Z"
      }
    }
  ]
}
```

---

## Templates gallery

Use the authenticated owner's gallery on the connected Eva server. Built-ins and local TOML files in `<EVA_HOME>/templates/` share one catalog. Listing and rendering use the host's setup checks. They do not start an agent, launch a job or install tools.

### `GET /api/local/templates`

List available templates with prerequisite status. Filters are optional.

- `level`: `chat`, `work`, or `build`
- `kind`: `chat`, `work`, or `factory`
- `ready`: `true` or `false`

Returns `400 Bad Request` if any filter value is invalid.

Example request

```http
GET /api/local/templates?level=chat&kind=chat HTTP/1.1
Authorization: Bearer <token>
```

One entry from the `200 OK` response

```json
{
  "templates": [
    {
      "id": "explain-new",
      "inputs": [
        {
          "name": "topic",
          "question": "What would you like explained?",
          "required": true
        },
        {
          "default": "a few short paragraphs",
          "name": "length",
          "question": "How long should the explanation be?",
          "required": false
        }
      ],
      "kind": "chat",
      "level": "chat",
      "needs": {
        "code_folder": false,
        "factory": false,
        "packs": [],
        "plugins": [],
        "tool_model": false
      },
      "needs_status": [],
      "overrides_built_in": false,
      "ready": true,
      "source": "built_in",
      "summary": "Explain a topic in plain words as if I were completely new to it.",
      "title": "Explain something from scratch"
    }
  ]
}
```

When a user template in `<EVA_HOME>/templates/` uses the same `id` as a built-in template, it replaces the built-in entry with `"source": "user"` and `"overrides_built_in": true`.

---

### `GET /api/local/templates/{id}`

Return the full details of one template, including its `prompt` / `body`, input definitions, prerequisite status, and any unmet prerequisites (`missing_needs`). Returns `404 Not Found` if no template has that `id`.

Example request

```http
GET /api/local/templates/explain-new HTTP/1.1
Authorization: Bearer <token>
```

Example response (`200 OK`)

```json
{
  "id": "explain-new",
  "revision": "e8f3838f5b55f82b4c05256a2d1752a4384dfa5af591af5dbdef1df47a9101d1",
  "editable": false,
  "title": "Explain something from scratch",
  "summary": "Explain a topic in plain words as if I were completely new to it.",
  "level": "chat",
  "kind": "chat",
  "action": "chat",
  "source": "built_in",
  "overrides_built_in": false,
  "prompt": "Please explain {topic} as if I am completely new to it. Use plain words, one everyday example, and keep it to {length}. At the end, suggest two good follow-up questions I could ask next.\n",
  "body": "Please explain {topic} as if I am completely new to it. Use plain words, one everyday example, and keep it to {length}. At the end, suggest two good follow-up questions I could ask next.\n",
  "inputs": [
    {
      "name": "topic",
      "question": "What would you like explained?",
      "required": true
    },
    {
      "name": "length",
      "question": "How long should the explanation be?",
      "default": "a few short paragraphs",
      "required": false
    }
  ],
  "needs": {
    "packs": [],
    "plugins": [],
    "code_folder": false,
    "factory": false,
    "tool_model": false
  },
  "needs_status": [],
  "missing_needs": [],
  "ready": true
}
```

---

### Personal templates

Look for `personal_templates` in the health feature list before offering changes. A detail response includes an opaque `revision` and an `editable` flag. Keep the revision from the detail shown to the user. Reopen after a `409 Conflict` and let the user review the current template before trying to save again.

| Request | JSON body | Successful response |
|---|---|---|
| `POST /api/local/templates` | `title`, `kind`, `prompt` and optional `summary` | Generated `id` and `revision` |
| `POST /api/local/templates` to duplicate | Same fields plus `copy_from` (source ID) and source `revision` | New `id` and `revision` |
| `PUT /api/local/templates/{id}` | Full replacement fields plus the current `revision` | Same `id` and updated `revision` |
| `DELETE /api/local/templates/{id}` | Current `revision` only | `ok: true` and deleted `id` |

Example creation body

```json
{
  "title": "Shift handoff",
  "kind": "chat",
  "prompt": "Prepare a handoff for {team} using these notes. {notes}"
}
```

Choose `chat`, `work` or `factory`. An edit or duplicate retains the original category and prerequisites. Matching questions keep their defaults. New `{names}` create required inputs. Names are ASCII identifiers and can contain hyphens after the first character. The title and optional summary take up to 100 and 240 characters respectively. The prompt takes up to 16 KiB, 64 opening braces and 16 distinct inputs with names up to 64 characters. Use `{{name}}` to preserve literal braces.

Only files saved by this editor and still in its format allow replacement or deletion. Built-ins and manually maintained files can be duplicated. A missing source returns `404`. Invalid fields or recognized secrets return `400`. All storage paths come from the serving Eva instance.

### `POST /api/local/templates/{id}/render`

Substitute inputs using the `values` map and any defaults. The app supplies the optional detail `revision` to reject a stale preview with `409 Conflict`. Filled answers are not written into the template. The expanded prompt is limited to 2 MiB. Returns `400 Bad Request` with `"missing_inputs"` when one or more required inputs are omitted, and `404 Not Found` if the template does not exist.

Example request

```http
POST /api/local/templates/explain-new/render HTTP/1.1
Authorization: Bearer <token>
Content-Type: application/json

{
  "values": {
    "topic": "demo-repo build caching"
  }
}
```

Example response (`200 OK`)

```json
{
  "id": "explain-new",
  "title": "Explain something from scratch",
  "kind": "chat",
  "level": "chat",
  "rendered": "Please explain demo-repo build caching as if I am completely new to it. Use plain words, one everyday example, and keep it to a few short paragraphs. At the end, suggest two good follow-up questions I could ask next.\n",
  "missing_inputs": [],
  "needs_status": [],
  "missing_needs": [],
  "ready": true
}
```

Missing required inputs (`400 Bad Request`)

```json
{
  "error": "Missing required input(s): topic",
  "code": "missing_inputs",
  "id": "explain-new",
  "missing_inputs": ["topic"]
}
```

---

## Coding sessions

Read-only discovery of earlier coding sessions via `eva-sessions`, plus daemon-tracked ended state in `<data_dir>/sessions-state.json`. Never spawns a shell on its own.

### `GET /api/local/sessions`

Lists discovered coding sessions for a folder (optional `?folder=<path>`, `?limit=<n>`, and `?harness=<name>`). Returns an empty `sessions` list when the folder is empty or missing. Never includes message text in the list response.

Request:

```http
GET /api/local/sessions?folder=/home/user/demo-repo&limit=20 HTTP/1.1
Authorization: Bearer <token>
```

Response (`200 OK`):

```json
{
  "checked_at": "2026-12-04T12:00:00Z",
  "folder": "/home/user/demo-repo",
  "sessions": [
    {
      "id": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
      "tool": "Claude Code",
      "harness": "Claude Code",
      "store": "account",
      "title": "Fix demo-repo build",
      "when": "2026-12-04T10:01:00Z",
      "date": "2026-12-04",
      "updated": "2026-12-04T10:01:00Z",
      "turns": 2,
      "command": "claude --resume sess-alpha",
      "ended": false,
      "ended_at": null
    }
  ]
}
```

### `GET /api/local/sessions/{id}`

Returns session metadata and recent turns (optional `?folder=<path>` and `?limit=<n>`). Returns `404 Not Found` when the session ID does not exist in the folder.

Request:

```http
GET /api/local/sessions/0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef?folder=/home/user/demo-repo HTTP/1.1
Authorization: Bearer <token>
```

Response (`200 OK`):

```json
{
  "id": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
  "tool": "Claude Code",
  "harness": "Claude Code",
  "store": "account",
  "folder": "/home/user/demo-repo",
  "title": "Fix demo-repo build",
  "when": "2026-12-04T10:01:00Z",
  "date": "2026-12-04",
  "updated": "2026-12-04T10:01:00Z",
  "command": "claude --resume sess-alpha",
  "ended": false,
  "ended_at": null,
  "total_turns": 2,
  "turns": [
    { "speaker": "user", "text": "Fix demo-repo build", "timestamp": "2026-12-04T10:00:00Z" },
    { "speaker": "assistant", "text": "Implemented the change safely.", "timestamp": "2026-12-04T10:01:00Z" }
  ]
}
```

### `POST /api/local/sessions/{id}/end`

Records the session as ended in `<data_dir>/sessions-state.json` (optional `?folder=<path>` or JSON body `{ "folder": "<path>" }`). Returns `404 Not Found` if the session does not exist.

Response (`200 OK`):

```json
{
  "id": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
  "ended": true,
  "ended_at": "2026-12-04T12:05:00Z"
}
```

### `POST /api/local/sessions/{id}/resume`

Returns the safe resume command and arguments for the session (optional `?folder=<path>` or JSON body `{ "folder": "<path>" }`) and clears any persisted ended state without spawning a shell. Returns `404 Not Found` if the session does not exist.

Response (`200 OK`):

```json
{
  "id": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
  "tool": "Claude Code",
  "harness": "Claude Code",
  "folder": "/home/user/demo-repo",
  "title": "Fix demo-repo build",
  "command": "claude --resume sess-alpha",
  "args": ["--resume", "sess-alpha"],
  "ended": false,
  "ended_at": null,
  "cleared_ended": true
}
```

---

## Projects

A project is a folder that chats belong to; see [Projects](projects.md). Present when `features` contains `projects`. Errors are `{"error": "<plain sentence>", "code": "<code>"}`.

Over HTTP (the web interface and the phone app) a project folder must be inside the home folder of the account `eva-d` runs as. This includes loopback HTTP. The local Unix socket and the owner-only Windows project pipe can register an existing folder outside home. A project can never be the home folder itself, the top of a disk, or Eva's data folder (or a folder inside it or containing it).

On Windows, a local folder listing can include `windows_project_add: true`. This tells the UI to show instructions for the tray and local CLI. It grants no additional HTTP access. The named pipe rejects remote clients and is unavailable when `[server].local_socket` is false or the Cloudflare Access email allowlist is enabled.

### `GET /api/local/projects`

Lists projects and suggestions. Order: shown projects by latest chat first (never-used last, by name), then switched-off ones. `shown: false` means switched off. `chats` counts chats in the project; `last_chat_at` is the newest chat's last activity. `folder_exists` is checked on every call. Suggestions are folders Eva already knows that are not projects yet (at most 12); `why` is `factory` (a code factory uses it), `sessions` (it has coding sessions), or `agent` (an agent's own folder).

```json
{
  "projects": [
    {
      "id": "p_81215b",
      "name": "web-app",
      "folder": "/home/dev/code/web-app",
      "shown": true,
      "folder_exists": true,
      "chats": 4,
      "last_chat_at": "2026-12-04T23:12:30Z",
      "created_at": "2026-12-04T23:11:55Z"
    },
    {
      "id": "p_672302",
      "name": "API server",
      "folder": "/home/dev/code/api-server",
      "shown": false,
      "folder_exists": true,
      "chats": 1,
      "last_chat_at": "2026-12-04T23:12:28Z",
      "created_at": "2026-12-04T23:11:55Z"
    }
  ],
  "suggestions": [
    { "folder": "/home/dev/code/notes-app", "name": "notes-app", "why": "agent" }
  ]
}
```

### `POST /api/local/projects`

Body: `{"folder": "/home/dev/code/web-app", "name": "optional"}`. `~` and paths relative to the home folder are accepted; links are resolved first. The name defaults to the folder's own name (at most 80 characters).

- `201 Created`: `{"project": { …project… }}`
- `409 Conflict` when the folder is already a project: `{"error": "This folder is already the project \"web-app\".", "code": "already_added", "project": { …existing project… }}`
- `400 Bad Request` with `code`:
  - `outside_home` — outside the home folder over HTTP: `"From here Eva can only use folders inside your home folder. To add a folder somewhere else, run this on the computer Eva runs on: eva project add <folder>"`
  - `folder_missing` — no such folder (or an empty `folder`)
  - `not_a_folder` — a file
  - `hidden_folder` — a name starting with a dot, over HTTP
  - `folder_not_allowed` — the home folder itself, the top of a disk, or Eva's data folder
  - `bad_request` — the body is not a JSON object

### `PATCH /api/local/projects/{id}`

Body: `{"name": "…"}` and/or `{"shown": false}` (switch off) or `{"shown": true}` (switch on). Returns `200 OK` with `{"project": { … }}`. Errors: `404` `no_such_project`, `400` `empty_name`, `400` `bad_request`.

### `DELETE /api/local/projects/{id}`

Forgets the project. The folder is never touched; its chats are kept and lose their project.

```json
{ "removed": true, "chats_kept": 1 }
```

`404` `no_such_project` when it does not exist.

### `GET /api/local/folders?path=<folder>`

The folder picker. Lists the folders (never files) directly inside `path`, which defaults to the home folder. HTTP only, and always limited to the home folder: `..`, links that lead outside it, and hidden folders are refused with the same `400` codes as above. Folders are sorted by name, hidden folders are left out, and at most 500 are returned (`truncated: true` when there were more). `parent` is `null` at the home folder. `is_repo` marks a folder holding a Git repository; `is_project` marks one that is already a project.

```json
{
  "path": "/home/dev/code",
  "parent": "/home/dev",
  "truncated": false,
  "folders": [
    { "name": "api-server", "path": "/home/dev/code/api-server", "is_repo": true, "is_project": true },
    { "name": "notes-app", "path": "/home/dev/code/notes-app", "is_repo": false, "is_project": false },
    { "name": "web-app", "path": "/home/dev/code/web-app", "is_repo": true, "is_project": true }
  ]
}
```

### Chats and projects

- `GET /api/dots/{id}/threads?limit=<n>` — every chat has `project_id` (a project id or `null`). Newest first. `limit` defaults to 200 and is capped at 1000; `has_more: true` means older chats were left out.
- `POST /api/dots/{id}/threads` — optional `"project_id"` starts the chat in a project; `404` `no_such_project` when it does not exist.
- `PATCH /api/dots/{id}/threads/{thread_id}` — body `{"title": "…"}` and/or `{"project_id": "p_…"}` (`null` or `""` for no project). Renaming does not change the chat's place in the list. Moving a chat resets the chat engine's saved working state for it so the next answer starts in the new folder; messages are kept. Errors: `404` `no_such_thread`, `404` `no_such_project`, `400` `empty_title`, `400` `bad_request`.

```json
{
  "id": "fbd95d0a-d2aa-454e-8ff6-f87ee6291482",
  "dot_id": "eva",
  "title": "Shopping list for the week",
  "project_id": "p_81215b",
  "created_at": "2026-12-04T23:12:30Z",
  "updated_at": "2026-12-04T23:12:30Z",
  "thread": { "…": "the same fields again" }
}
```

---

## Phone pairing

Connects the iPhone app with a one-time code instead of typing the sign-in token; see [Connect the iPhone app](phone.md). Present when `features` contains `phone_pairing`. The `/api/local/phone/*` routes need the sign-in token (and Cloudflare Access when configured); `POST /api/pair/claim` needs no token. Errors are `{"error": "<plain sentence>"}`.

The same routes connect a browser on another computer: `eva connect` asks for a code with `"for": "browser"`, and the web interface's sign-in page hands that code to `POST /api/pair/claim`; see [Run Eva on a server](server.md) and [A code for a browser](#a-code-for-a-browser).

At most one code waits at a time, for a phone or for a browser, kept in memory only (a restart of `eva-d` drops it). A code is 128 random bits from the operating system, written as 32 lowercase hex characters. It works once and for 10 minutes.

### The pairing link

The code the phone scans is this link:

```text
eva://pair?v=1&name=<server name>&u=<base URL>[&u=<base URL>…]&code=<one-time code>
```

- `name` and every `u` are percent-encoded. There are at most 8 `u`.
- A base URL is `http(s)://host[:port]` with no trailing slash, path or query, for example `http://192.168.1.20:4310` or `https://eva.example.com`.
- Order: same-network addresses first, then VPN addresses (`100.64.0.0/10` or `*.ts.net`), then public `https://` addresses. The phone tries them in this order.

### `POST /api/local/phone/pair`

Makes a new code (replacing one that is still waiting) and works out the addresses a phone can use:

- from the address Eva listens on (`[server].bind`): when it is loopback only, no network address is offered; when it is one network address, that address is offered (`http://<ip>:<port>`); when it is `0.0.0.0` or `::`, the computer's home-network address is offered, plus its VPN address when it has one in `100.64.0.0/10`;
- the addresses saved in `<data_dir>/phone-addresses.json` (`{"urls": [...]}`);
- the `urls` in the body, which are checked and then saved to that file for next time.

Body (optional): `{"urls": ["https://eva.example.com"], "name": "studio", "for": "browser"}`. `for` says what the code is made for: the text `"browser"` means a browser on another computer; left out, or with any other value, it means a phone. `name` defaults to the computer's host name (at most 40 characters), else `Eva`. An address must be `http` or `https` with a host and no user name, password, query or fragment; a trailing slash is removed. Plain `http://` is accepted only for private, loopback and VPN (`100.64.0.0/10`) addresses, `.local` and `.ts.net` names and bare host names; anything else must be `https://`.

Response (`200 OK`):

```json
{
  "code": "<32 hex characters>",
  "link": "eva://pair?v=1&name=studio&u=http%3A%2F%2F192.168.1.20%3A4310&u=https%3A%2F%2Feva.example.com&code=<code>",
  "urls": ["http://192.168.1.20:4310", "https://eva.example.com"],
  "addresses": [
    { "url": "http://192.168.1.20:4310", "kind": "same_network" },
    { "url": "https://eva.example.com", "kind": "internet" }
  ],
  "name": "studio",
  "expires_at": "2026-12-05T12:10:00Z",
  "ttl_seconds": 600,
  "qr_svg": "<svg …>…</svg>",
  "listening": { "bind": "0.0.0.0:4310", "loopback_only": false },
  "notes": []
}
```

- `addresses` is `urls` with a `kind` each: `same_network`, `vpn` or `internet`.
- `qr_svg` is the link drawn as a QR code: dark squares on white, with the margin included.
- `notes` are plain sentences for the person at the computer, for example that Eva only listens on this computer and how to change that.
- When there is not a single usable address the answer is still `200 OK`, with `urls: []`, `addresses: []`, and `code`, `link`, `qr_svg`, `expires_at` and `ttl_seconds` all `null`; `notes` then explain the three ways to make the computer reachable (same Wi-Fi with `eva serve lan --apply` and a restart, a VPN such as Tailscale, or a public `https://` address through a tunnel or reverse proxy followed by `eva phone --url https://…`).
- `409 Conflict` when no sign-in token is set (the message says to run `eva setup`). Over the network every protected route already answers `401` then, so this answer comes from the local socket (`<data_dir>/run/eva.sock`), which serves the four `/api/local/phone/*` routes for `eva phone` on the computer itself. The claim route is not on the local socket.
- `400 Bad Request` when an address in `urls` cannot be used, with a plain message saying why.

#### A code for a browser

With `"for": "browser"` in the body, the code is made for a browser on another computer (this is what `eva connect` sends). The answer has every field above and two more:

```json
{
  "for": "browser",
  "browser_links": [
    { "url": "http://192.168.1.20:4310/app/#pair=<code>", "kind": "same_network" },
    { "url": "https://eva.example.com/app/#pair=<code>", "kind": "internet" }
  ]
}
```

- `browser_links` has one link per address in `urls`, in the same order: the address, `/app/`, then `#pair=` and the code. The code is in the part after `#`, which a browser does not send to a server. Opening a link shows the web interface's sign-in page with one button, **Connect this browser**; pressing it sends the code to `POST /api/pair/claim`.
- `for` and `browser_links` are only in the answer to a start that asked for a browser. A start without `"for": "browser"` gets exactly the fields listed above, as before. An Eva from before this field ignores `for`, answers without the two fields and makes a phone's code, which a browser can still use; it is then remembered as a phone.
- When Eva listens beyond the computer itself but no address was found, a start for a browser still makes a code (`urls`, `addresses` and `browser_links` empty, `link` and `qr_svg` `null`), because a person can open Eva at an address they already use and paste the code into the sign-in page. When Eva listens only on the computer itself and no address is saved, no code is made, as for a phone.
- `link`, `qr_svg` and `notes` are the same as for a phone. Several of the `notes` talk about a phone, so `eva connect` prints its own sentences and takes only the note about plain `http://` from them.
- The `409 Conflict` message for a browser says that a browser on another computer cannot sign in, and to run `eva setup`.

### `GET /api/local/phone/pair`

Whether a code is waiting and for what, the last phone or browser that connected, and the saved addresses. Never returns the code.

```json
{
  "waiting": true,
  "expires_at": "2026-12-05T12:10:00Z",
  "waiting_for": "phone",
  "last_claim": { "device_name": "iPhone", "kind": "phone", "at": "2026-12-05T12:01:12Z" },
  "saved_urls": ["https://eva.example.com"]
}
```

`waiting_for` and `last_claim.kind` are `"phone"` or `"browser"`: what the waiting code, and the code that was last used, were made for. `expires_at`, `waiting_for` and `last_claim` are `null` when there is nothing to show. An Eva from before browsers could connect leaves out `waiting_for` and `kind`; read a missing value as `"phone"`.

### `DELETE /api/local/phone/pair`

Cancels the waiting code.

```json
{ "cancelled": true }
```

`cancelled` is `false` when no code was waiting.

### `DELETE /api/local/phone/addresses`

Body: `{"url": "https://eva.example.com"}`. Forgets a saved address.

```json
{ "removed": true, "saved_urls": [] }
```

### `POST /api/pair/claim`

The phone hands over the code and gets the sign-in token. **No token is needed** for this route. A browser that opened a link from `eva connect` uses the same route with the same request and gets the same answer.

Request:

```json
{ "code": "<32 hex characters>", "device_name": "iPhone" }
```

`device_name` is trimmed, control characters are removed, it is cut to 64 characters, and it defaults to `iPhone` (to `Browser` when the code was made for a browser). The web interface sends a plain name such as `Firefox on Linux`. The body may be at most about 2 KB. Nothing in the request says whether the caller is a phone or a browser: that was decided when the code was made, by the token-protected start.

Response (`200 OK`):

```json
{ "token": "<the sign-in token>", "server_name": "studio", "version": "0.11.0" }
```

This is the only answer from Eva that contains the sign-in token. The code is used up; Eva remembers the device name, what the code was made for and the time (shown by `GET /api/local/phone/pair`) and writes `phone_paired` with the device name to its audit trail, or `browser_paired` when the code was made for a browser. The token and the code are never written there.

Errors:

- `403 Forbidden` — wrong code.
- `410 Gone` — no code is waiting, it expired, or it was already used. Five wrong codes against one waiting code cancel it, so the next try also gets `410`.
- `429 Too Many Requests` with `Retry-After` — 10 failed tries within 10 minutes from one address.
- `400 Bad Request` — the body is not the JSON above, or is larger than about 2 KB.

Wrong codes (`403`) and claims with no live code (`410`) count as failed tries; `400` does not. A successful claim clears the count for that address.

---

## Custom MCP servers

Manage user-defined Model Context Protocol (MCP) servers saved in `<data_dir>/custom-mcp-servers.json`. New servers default to `"enabled": false` and cannot be executed for validation until the caller explicitly passes `"command_approved": true`.

### `GET /api/local/mcp-servers`

List all saved custom MCP servers.

Request:

```http
GET /api/local/mcp-servers HTTP/1.1
Authorization: Bearer <token>
```

Response (`200 OK`):

```json
{
  "servers": [
    {
      "id": "demo-server",
      "name": "Demo MCP Server",
      "transport": {
        "kind": "stdio",
        "command": "/home/user/demo-repo/bin/demo-mcp",
        "args": ["--stdio"],
        "env_keys": []
      },
      "enabled": false,
      "approved_command": false,
      "created_at": "2026-12-04T12:00:00Z",
      "notes": "Local helper tools"
    }
  ]
}
```

### `POST /api/local/mcp-servers`

Add a new custom MCP server. Always saves with `"enabled": false` and `"approved_command": false`. Returns `201 Created` on success, or `400 Bad Request` on invalid input or duplicate `id`.

Request:

```http
POST /api/local/mcp-servers HTTP/1.1
Authorization: Bearer <token>
Content-Type: application/json

{
  "id": "demo-server",
  "name": "Demo MCP Server",
  "transport": {
    "kind": "http",
    "url": "https://example.com/mcp"
  },
  "notes": "Example endpoint"
}
```

Response (`201 Created`): returns the saved server object.

### `PUT /api/local/mcp-servers/{id}/enabled`

Enable or disable a saved custom MCP server. Returns `200 OK` with the updated server object, or `404 Not Found` if unknown.

Request:

```http
PUT /api/local/mcp-servers/demo-server/enabled HTTP/1.1
Authorization: Bearer <token>
Content-Type: application/json

{
  "enabled": true
}
```

### `POST /api/local/mcp-servers/{id}/validate`

Validate a saved custom MCP server in an isolated sandbox (minimal environment, temporary working directory, bounded timeout). Refuses with `400 Bad Request` and `"code": "approval_required"` unless `"command_approved": true`. Returns `404 Not Found` if unknown, `502 Bad Gateway` if the MCP handshake or `tools/list` fails, or `200 OK` with a `ValidationReport`.

Request:

```http
POST /api/local/mcp-servers/demo-server/validate HTTP/1.1
Authorization: Bearer <token>
Content-Type: application/json

{
  "command_approved": true,
  "timeout_ms": 5000
}
```

Response (`200 OK`):

```json
{
  "ok": true,
  "server_name": "demo-server",
  "tools": [],
  "elapsed_ms": 42,
  "warnings": []
}
```

### `DELETE /api/local/mcp-servers/{id}`

Remove a saved custom MCP server. Returns `200 OK` with `{ "removed": { ... } }`, or `404 Not Found` if unknown.

Request:

```http
DELETE /api/local/mcp-servers/demo-server HTTP/1.1
Authorization: Bearer <token>
```

---

## Built-in Makers

Stage 7 built-in Guarded Makers let a person scaffold a local skill or a minimal stdio MCP server with strict validation before anything is offered. Nothing is switched on automatically (`enabled: false`).

### `GET /api/local/makers`

Return metadata for the built-in makers (`skill` and `mcp`), their `guarded` autonomy level, and their validation rules.

Request:

```http
GET /api/local/makers HTTP/1.1
Authorization: Bearer <token>
```

Response (`200 OK`):

```json
{
  "makers": [
    {
      "id": "skill",
      "kind": "skill_maker",
      "name": "Skill Maker",
      "level": "guarded",
      "description": "Builds a staged skill folder with SKILL.md, validates frontmatter and scans for leaked secrets, and leaves it disabled until approved.",
      "validation_rules": [
        "Name must be a lowercase slug (ASCII letters, digits, hyphens; no '..' or path separators).",
        "SKILL.md must have valid YAML frontmatter with name and a description of at least 10 characters.",
        "Instructions must be non-empty and must not contain leaked secrets or tokens.",
        "Failed validations delete the staged folder immediately; valid skills start disabled (enabled: false)."
      ],
      "auto_enable": false
    },
    {
      "id": "mcp",
      "kind": "mcp_maker",
      "name": "MCP Maker",
      "level": "guarded",
      "description": "Scaffolds a minimal local stdio MCP server with zero network calls and registers it disabled until explicitly approved.",
      "validation_rules": [
        "Server id must be a lowercase slug (ASCII letters, digits, hyphens; no '..' or path separators).",
        "Tool name must be a lowercase identifier (ASCII letters, digits, hyphens, underscores).",
        "Generated script is never executed during scaffolding; sandbox validation requires explicit command_approved: true.",
        "Registered servers always start disabled (enabled: false)."
      ],
      "auto_enable": false
    }
  ]
}
```

### `POST /api/local/makers/skill`

Scaffold and immediately validate a skill under `<data_dir>/skills-staged/<name>/SKILL.md`. If validation fails (bad slug, short description, empty instructions, or a detected secret), the staged folder is deleted and `400 Bad Request` (`"code": "invalid_skill"`) is returned. Valid skills return `201 Created` with `enabled: false` and the validation report.

Request:

```http
POST /api/local/makers/skill HTTP/1.1
Authorization: Bearer <token>
Content-Type: application/json

{
  "name": "release-notes",
  "description": "Summarizes merged pull requests into plain release notes.",
  "instructions": "Group commit titles into Fixes and Changes."
}
```

Response (`201 Created`):

```json
{
  "name": "release-notes",
  "dir": "/home/user/.eva/skills-staged/release-notes",
  "enabled": false,
  "validation": {
    "valid": true,
    "name": "release-notes",
    "description": "Summarizes merged pull requests into plain release notes.",
    "file_count": 1,
    "errors": [],
    "warnings": []
  }
}
```

### `POST /api/local/makers/mcp`

Scaffold a minimal, zero-network local stdio MCP server under `<data_dir>/mcp-staged/<id>/server.py` and register it in `custom-mcp-servers.json` with `enabled: false`. When `validate` is `true`, sandboxed validation runs in a scrubbed environment and requires `command_approved: true` (otherwise returns `400 Bad Request` with `"code": "approval_required"` and removes the staged folder).

Request:

```http
POST /api/local/makers/mcp HTTP/1.1
Authorization: Bearer <token>
Content-Type: application/json

{
  "id": "demo-echo",
  "name": "Demo Echo MCP",
  "tool_name": "echo_text",
  "tool_description": "Echoes the provided input string back to the caller.",
  "validate": true,
  "command_approved": true
}
```

Response (`201 Created`): returns `{ "server": { "enabled": false, ... }, "scaffold": { "enabled": false, ... }, "validation": { "ok": true, ... } }`.

---

## Model order

The order of the models Eva uses for chat, and which of them are switched on, while she runs. The file (`[[lanes]]` in `<EVA_HOME>/eva.toml`, or the older `[models]` tiers) is the base; the owner's choice is stored by the daemon (setting `models.order`) and laid over it. A change counts from the next chat turn, routine and note summary, without a restart; a turn that is already running keeps the models it started with. `GET /api/overview` (`models`) and `GET /api/local/lanes` follow the new order, and a model the owner switched off shows `enabled: false` there.

The same three routes also exist on the local socket (no token), so the command line works on the computer itself. Each change writes one audit line `model_order_changed`. Feature flag: `model_order`.

Not covered: the fixed preset order of the live lookup helper (`omp_subagent.rs`).

### `GET /api/models/order`

Answers at once (it does not ask the models anything).

```http
GET /api/models/order HTTP/1.1
Authorization: Bearer <token>
```

Response (`200 OK`):

```json
{
  "source": "owner",
  "changed_at": "2026-12-06T09:12:00Z",
  "changed_by": "app",
  "answers_first": "backup",
  "lanes": [
    {
      "id": "backup",
      "label": "Backup model",
      "kind": "openai",
      "kind_label": "OpenAI-compatible server",
      "model": "demo-4b",
      "fast_model": null,
      "host": "127.0.0.1:8082",
      "on": true,
      "off_by": null,
      "ready": true,
      "not_ready_reason": null,
      "read_only": false,
      "purposes": ["reasoning"]
    },
    {
      "id": "local-gpu",
      "label": "Local model",
      "kind": "openai",
      "kind_label": "OpenAI-compatible server",
      "model": "demo-9b",
      "fast_model": null,
      "host": "127.0.0.1:8081",
      "on": true,
      "off_by": null,
      "ready": true,
      "not_ready_reason": null,
      "read_only": false,
      "purposes": ["reasoning", "fast_tool", "compaction"]
    }
  ],
  "config_order": ["local-gpu", "backup"],
  "notes": []
}
```

- `source`: `"owner"` when a stored choice exists, else `"config"` (then `changed_at` and `changed_by` are `null`).
- `changed_by`: `"app"` when the change came with the sign-in token (web interface, iPhone app), `"computer"` when it came over the local socket (command line).
- `answers_first`: the first model that is switched on and ready; `null` when none is.
- `lanes`: in the order Eva tries them now. `kind` is `"vertex"`, `"openai"` or `"cli"`; `host` is set for `"openai"` models only. `on` is `false` when the model is switched off, and `off_by` says by whom (`"owner"` or `"config"`). `ready` is `false` when the model's key could not be found at start. An empty `purposes` list in the file is shown as all three.
- `config_order`: the order in the file.
- `notes`: plain sentences worth showing; may be empty.

### `PUT /api/models/order`

A JSON object with at least one of these keys:

- `"order": ["id", ...]`: these models come first, in this order; the others keep the file's order after them. Replaces the stored order.
- `"off": ["id", ...]`: the complete set of models the owner switched off. Replaces the stored set; `[]` switches them all back on. A model that is off in the file stays off whatever is sent.
- `"first": "id"`: use this model now: it moves to the front and is taken out of the owner's off set. Applied after `order` and `off` when sent together.

```http
PUT /api/models/order HTTP/1.1
Authorization: Bearer <token>
Content-Type: application/json

{ "first": "backup" }
```

Response (`200 OK`): the same body as `GET`, after the change.

Refusals (nothing is changed; `error` is a full sentence to show as is):

| Status | `code` | When |
|---|---|---|
| `400` | `bad_request` | Not JSON, no known key, or wrong types. |
| `422` | `unknown_lane` | An id that is not in the file (`lane` names it). |
| `422` | `duplicate_lane` | An id given twice (`lane` names it). |
| `422` | `nothing_left_on` | The change would leave no model switched on. |
| `409` | `off_in_file` | `first` names a model that is off in the file (`lane` names it); the sentence says to switch it on with `eva lanes on <id>` and restart Eva. |
| `500` | `storage_error` | The choice could not be saved. |

```json
{ "error": "Spare model is switched off in Eva's settings file. Switch it on with `eva lanes on spare` and restart Eva, then try again.", "code": "off_in_file", "lane": "spare" }
```

A stored id that is no longer in the file is ignored, and dropped at the next change.

### `DELETE /api/models/order`

Forgets the owner's choice. Response (`200 OK`): the `GET` body, with `source` `"config"`.

---

## Run route

Who does the work when Eva starts a Workbench run: `default` (Eva picks the agent for each run) or `agy-only` (every run uses the Antigravity command line with the owner's Gemini subscription; nothing falls back to another provider). Under `default`, Eva's first pick is the agent she uses when nothing else names one. See [Who does the work](who-does-the-work.md).

Both routes also exist on the local socket (no token). Feature flags: `run_route`, and `run_route_first_pick` for the first pick.

### `GET /api/workbench/route`

Response (`200 OK`, shortened):

```json
{
  "policy": "default",
  "policy_label": "Eva chooses",
  "source": "config",
  "changed_at": null,
  "detail": "Eva picks the agent for each task from the ones installed on your server.",
  "default_profile": "claude-cli",
  "default_profile_source": "owner",
  "can_set_default_profile": true,
  "run_profile": "claude-cli",
  "agy": { "installed": false, "version": null, "enforced_by_wb": false },
  "profiles": [
    { "id": "claude-cli", "label": "Claude subscription", "installed": true, "allowed": true },
    { "id": "agy-cli", "label": "Antigravity (Gemini subscription)", "installed": false, "allowed": true }
  ],
  "workflows": [
    { "id": "explain-loop", "label": "Plan first, then build", "detail": "..." }
  ],
  "run_folders": [
    { "kind": "default", "path": "/home/user/demo-repo", "name": "demo-repo", "exists": true, "inside": true },
    { "kind": "scratch", "path": "/home/user/eva-scratch", "name": "eva-scratch", "exists": false, "inside": true },
    { "kind": "listed", "path": "/home/user/work", "name": "work", "exists": true, "inside": true },
    { "kind": "project", "path": "/home/user/web-app", "name": "web-app", "exists": true, "inside": true }
  ]
}
```

- `default_profile`: Eva's first pick now. `default_profile_source` is `"owner"` when the owner chose it (stored as the setting `workbench.default_profile`), else `"config"` (`[workbench] default_profile` in the file, or `omp-gemini` when the file names none).
- `run_profile`: the agent a run started now uses when it names none: `agy-cli` under `agy-only`, else `default_profile`.
- `run_folders`: the folders a run may start in, in this order: `default` (`[workbench] default_repo`), `scratch` (the scratch folder), one `listed` entry for each `[workbench] run_folders` entry, then one `project` entry for each [project](#projects) that is switched on. `path` is the real path when the folder exists. A folder named twice is listed once. The scratch folder may have `exists: false`: Eva creates it when a run asks for `"repo": "scratch"`. A run may also start in a folder inside one of these. See [Starting a run](#starting-a-run). `inside` says whether a folder inside it may be used too: it is `false` only for a `default` or `scratch` folder that is the home folder or the root of a disk. Older apps that know only `default`, `scratch` and `listed` can treat `project` like `listed`.

### `PUT /api/workbench/route`

A JSON object with `policy` and/or `default_profile`:

```http
PUT /api/workbench/route HTTP/1.1
Authorization: Bearer <token>
Content-Type: application/json

{ "default_profile": "claude-cli" }
```

- `"policy"`: `"default"` or `"agy-only"`.
- `"default_profile"`: one of the profile ids, or `null` / `""` to go back to the file's value. Under `agy-only` it is kept but not used.

Response (`200 OK`): the `GET` body after the change. Everything is checked before anything is stored.

| Status | `code` | When |
|---|---|---|
| `422` | `invalid_policy` | Not JSON, neither key sent, or a policy that is not `default` or `agy-only`. |
| `422` | `unknown_profile` | `default_profile` is not one of the known profiles. |
| `409` | `agy_missing` | `agy-only` while Antigravity (`agy`) is not installed on the server. |
| `409` | `profile_missing` | `default_profile` is known, but its program is not installed on the server. |
| `500` | `storage_error` | The choice could not be saved. |

Each change writes an audit line: `workbench_route_changed from=… to=…` for the policy, `workbench_first_pick_changed from=… to=…` for the first pick.

---

## Starting a run

Feature flag: `run_start`.

### The folders a run may start in

A run starts only in `[workbench] default_repo`, in the scratch folder (`[workbench] scratch_repo`), in a folder listed under `[workbench] run_folders`, in the folder of a project that is switched on, or in a folder inside one of those. `GET /api/workbench/route` lists them as `run_folders`. A project counts from the moment it is added or switched on, without a restart; a switched-off or removed project does not count.

Before the check, Eva resolves the folder that was asked for and each allowed folder to its real path: `~/` is expanded, a relative path is taken from the folder Eva was started in (so `default_repo = "."` is that folder), and links and `..` are followed. A link inside an allowed folder that points outside it is therefore refused. The run is started in the real path that was checked. `"repo": "scratch"` (any case) means the scratch folder, which Eva creates when it is missing.

The check is made inside the launch itself, so it holds for every way of starting a run: `POST /api/wb/launch`, `POST /api/wb/swarm`, a run asked for in chat, `/wb` on the message bot, and a recording handed to the Workbench.

A run asked for in a chat that belongs to a project, with no folder named, starts in the project's folder instead of `default_repo`. When that project is switched off, the run is refused with a sentence that says so (unless its folder is allowed anyway).

### `POST /api/wb/launch`

Starts one Workbench run in the background.

```http
POST /api/wb/launch HTTP/1.1
Authorization: Bearer <token>
Content-Type: application/json

{
  "dot_id": "eva",
  "repo": "/home/user/work/services/api",
  "profile": "claude-cli",
  "workflow": "explain-loop",
  "task": "Find out why the login test fails"
}
```

- `dot_id` (optional): the assistant the run is started as (defaults to `eva`). Its capability must allow starting runs (`worktree_write` or `orchestrator`). The web interface sends `eva`.
- `repo` (optional): the folder, or `scratch`. When both `repo` (or `folder`) and `project_id` are omitted or empty, Eva automatically provisions a valid Git scratch repository at `<data_dir>/workspaces/scratch` (with repo-local Git author config and an initial empty commit).
- `profile` (optional): one of the `profiles` ids of the run route. Under `agy-only` the run uses `agy-cli` whatever is sent.
- `workflow` (optional): `explain-loop` (plan, then wait for the owner), `sdlc` or `direct`.
- `task`: the task text.

On success (`200 OK`), returns `{ "ok": true, "output": "...", "run_id": "...", "folder": "...", "workflow": "...", "agent": "..." }`.

Response (`200 OK`): `{ "ok": true, "output": "<the line wb printed>" }`. The run shows up in `GET /api/runs` a moment later. The start is written to the audit log (`launch_wb_run`).

| Status | `code` | When |
|---|---|---|
| `404` | none | There is no assistant with that `dot_id`. |
| `403` | `policy_denied` | The assistant may not start runs. Audit line `policy_denied`. |
| `403` | `folder_not_allowed` | The folder exists but is not an allowed folder or inside one. `error` names the setting: "Eva starts runs only in her default folder, the scratch folder, the folders of projects that are switched on, and the folders listed under `[workbench] run_folders` in eva.toml. Add /home/user/other to that list and restart Eva, or add it as a project." Audit line `launch_wb_refused`. |
| `422` | `folder_not_found` | The folder does not exist on the server. |
| `422` | `folder_missing` | `repo` is empty. |
| `500` | `scratch_unavailable` | The scratch folder could not be created. |
| `502` | none | `wb` did not start the run; `error` carries what it said. |

`POST /api/wb/swarm` answers the same folder refusals for its `repo` (`folder_not_allowed`, `folder_not_found`, `folder_missing`, `scratch_unavailable`).

### Approving a run with another folder or agent

Feature flag: `run_approval_changes`.

When a chat asks to start a run and the run needs approval, its `harness_tool` card (in `GET /api/approvals`) carries the values the run would use in `action_payload_json`:

```json
{
  "tool": "start_workbench_run",
  "summary": "Start a Workbench run in demo-repo",
  "detail": "Repository: demo-repo (/home/user/demo-repo)\nAgent: Gemini on Vertex\nWorkflow: explain-loop\nTask: Make a small terminal game",
  "run": {
    "repo": "/home/user/demo-repo",
    "profile": "omp-gemini",
    "workflow": "explain-loop",
    "policy": "default",
    "task": "Make a small terminal game"
  }
}
```

`run.repo` is the real path of the folder; `run.policy` is the run route this run uses (`agy-only` also when the chat message asked for it).

To approve with another folder and/or agent, send them as `overrides`:

```http
POST /api/approvals/<id>/decide HTTP/1.1
Authorization: Bearer <token>
Content-Type: application/json

{ "decision": "approve", "overrides": { "repo": "/home/user/web-app", "profile": "claude-cli" } }
```

- `repo`: a folder a run may start in (one of `run_folders`, a folder inside one, or `scratch`), checked the same way as for `POST /api/wb/launch`.
- `profile`: one of the run route's `profiles` ids whose program is installed.
- Send only what changed. A value equal to what the card shows is no change. Without `overrides` (or with `null` or `{}`), the decision is exactly what it was before this feature.
- `overrides` count only with `"decision": "approve"`; with `"decline"` they are ignored and the card is declined.

Everything is checked before anything is decided. A refusal leaves the card waiting and starts nothing, so the person can choose again; it is written to the audit log (`approval_run_change_refused`).

| Status | `code` | When |
|---|---|---|
| `400` | `bad_overrides` | `overrides` is not an object, has a field other than `repo` and `profile`, or a value that is not text. |
| `422` | `overrides_not_allowed` | The card is not a waiting run's card (`start_workbench_run`). |
| `403` | `folder_not_allowed` | The folder is not a folder a run may start in (links and `..` are followed first). |
| `422` | `folder_not_found` | The folder does not exist on the server. |
| `422` | `unknown_agent` | Eva has no agent with that id. |
| `422` | `agent_not_installed` | The agent's program is not installed on the server. |
| `409` | `agy_only` | The run uses `agy-only`, and the agent asked for is not `agy-cli`. |

On success the answer is the usual decision answer. Its `card` already shows the final values: `title`, `body`, `summary`, `detail`, `run.repo` and `run.profile` name the folder and agent the run uses, `run.changed` lists what changed (`["repo"]`, `["profile"]` or both), and the body ends with "You changed the folder and the agent before approving." (or the folder, or the agent). Only the folder and the agent can change: the task, the workflow, the route rule and the kind of action stay those of the card. The change is written to the audit log as `approval_run_changed card=… repo: <before> -> <after> profile: <before> -> <after>`. An `Idempotency-Key` stands for the decision and the changes sent with it: the same key with other changes is refused with `422 idempotency_key_reused`.

---

## Replying to a run

Feature flag: `run_reply`.

Use the raw Workbench `status` on list and detail rows to decide what to show. The older `state` groups remain compatible. In `GET /api/overview`, `runs.running` includes the `runs.queued` subset and `runs.waiting` includes the `runs.paused` subset. These counts cover the full snapshot, even when `active` shows only five runs. Subtract each subset once for the exact counts. Older servers can omit the subsets. If `available` is false the counts are unavailable.

| Workbench status | State | Next step |
| --- | --- | --- |
| `queued` | `running` | Queued. No live activity or reply prompt. |
| `paused` | `waiting` | Paused. A previous question or plan does not establish a current request. |
| `needs_input` | `waiting` | Review the question before replying. |
| `awaiting_approval` | `waiting` | Review the decision. A plan may take feedback. A safety finding needs separate approval. |

For a safety finding (`stage.id` is `guardrails`), review `wb status <run-id>` or `wb inbox` on the Eva host. A linked pending card is identified by `needs.approval_id`. Check the current finding before using that card or choosing `wb approve <run-id>` or `wb reject <run-id>`. The reply endpoint refuses this decision even with `execute: true`.

A run that accepts a reply carries what the agent wrote in `GET /api/runs/{id}`:

```json
{ "run": { "id": "run-20261203-150000-c3d4", "status": "awaiting_approval", "state": "waiting", "plan": { "text": "## Plan\n1. ...", "truncated": false } } }
```

`plan` is `null` if a run does not take a reply or has written nothing yet. The run list does not carry it.

When `needs.separate_review` is true the decision requires a dedicated review even if the stage is absent. A detail with `reply_available: false` cannot take a reply. When available, keep the opaque `reply_revision` with the exact request shown to the user. Older hosts may omit these fields.

### `POST /api/runs/{id}/reply`

```http
POST /api/runs/run-20261203-150000-c3d4/reply HTTP/1.1
Authorization: Bearer <token>
Content-Type: application/json

{ "text": "Keep the old key names.", "execute": false }
```

- `text`: the reply, at most 8000 characters.
- `expected_reply_revision` is optional for older clients. Send the value from the reviewed detail when available. A changed question returns HTTP 409 with `request_changed`. Refresh and ask the user to review before sending again. Omitting the revision only protects the request from the host's fresh lookup.
- `execute` defaults to `false`, which sends feedback. In an explain-loop plan review this requests another plan. In other workflows a reply may continue the work. Set `true` only to explicitly proceed.
- `dot_id` (optional): the assistant whose capability is checked, as for `POST /api/wb/launch`. `eva` when left out.

Eva looks up the current request with `wb status <id> --json`. With a supporting worker it passes `--expected-reply-revision` to `wb reply`. The worker compares the saved checkpoint and starts the run in one database update. Only one reply can take the same waiting decision. A byte-for-byte restoration including the timestamp is indistinguishable from that decision. An older worker without `reply_revision` only supports the host's check before dispatch and can change between the check and the reply.

Eva passes each argument separately, adding `-x` only for `execute: true`. A literal `-x` after `--` remains text. Eva never retries a refused command without its revision.

Response (`200 OK`):

```json
{ "ok": true, "run_id": "run-20261203-150000-c3d4", "execute": false, "output": "<the line wb printed>" }
```

`wb` carries on in the background, so the run can still read `waiting` for a moment after a reply was accepted.

| Status | `code` | When |
|---|---|---|
| `404` | `assistant_not_found` | There is no assistant with that `dot_id`. |
| `403` | `policy_denied` | The assistant may not start runs. Audit line `policy_denied`. |
| `422` | `empty_reply` | `text` is empty. |
| `422` | `reply_too_long` | `text` has more than 8000 characters. |
| `404` | `not_found` | There is no run with that id on this computer. |
| `409` | `not_waiting` | Workbench did not report a current request for a reply, or the run needs a separate safety decision. |
| `409` | `request_changed` | The reviewed request changed or is no longer available. |
| `503` | `reply_unconfirmed` | The worker may have accepted the reply. Read the current run before deciding what to do. |
| `503` | `wb_unavailable` | `wb` could not be started. |
| `502` | `wb_failed` | `wb` refused the reply; `error` carries what it said. |
| `504` | `wb_timeout` | `wb` did not answer in time. Check the run before replying again. |

A reply that was sent writes the audit line `run_reply` (assistant, run, `execute`, number of characters; not the text). A reply that was refused because of the run (`not_found`, `not_waiting`) or by `wb` writes `run_reply_failed` with the code.

---

## Harness and FreeHand settings

Feature flag: `freehand`.

### `GET /api/settings/harness`

The read-only `assistant_engines` map contains explicit engine overrides from `[agents.<id>]`, such as `{"scout":"omp"}`. The same map is included after a successful settings update. A fresh chat uses an assistant override before the global preference. An explicit draft or an existing conversation retains its own destination.

Returns the active `chat_engine` (`harness`, `freehand`, `omp`, `pi`, `claude`, `codex`, `agy`, or `classic`), `chat_mode` (`chat`, `freeform`, `plan`, or `build`), detected `available_agents` (with `available`, `ready`, `supports_chat`, `supports_runs`, `supports_plan`, `login_preset`, and `wb_profile` — without ever reading vendor tokens), `wb_options` (`workflows` and `profiles` for the Chat quick-run launcher), `freehand` capability/Vertex ADC readiness status, and reachable `local_lanes`.

### `GET /api/local/harness-defaults` and `PUT /api/local/harness-defaults`

These owner routes manage defaults on the computer running this Eva server. GET retains historical machine entries for compatibility. PUT accepts only `machine: "local"` or an omitted machine. A paired label returns 400 and leaves stored choices intact. Open Eva on the paired computer to change its settings.

Specify `harness` as `eva`, `omp`, `pi` or `freehand`. Supply a saved API connection in `default_account_id`, or omit the account and set `default_preset` to `default` or an enabled Eva Native `lane:<id>`. When replacing a preferred sign-in with an API connection, supply its reviewed ID in `expected_preferred`. A changed preference returns 409. FreeHand’s API choice affects Work only. Pi uses its account in Chat only.

### `PUT /api/settings/harness`

Persists changes to `<EVA_HOME>/eva.toml` and applies them immediately without restarting `eva-d`, writing an audit line `harness_settings_updated`. Accepts any subset of:

```json
{
  "chat_engine": "freehand",
  "chat_mode": "freeform",
  "freehand": {
    "provider": "vertex",
    "model": "google/gemini-4-neon",
    "effort": "medium",
    "local_lane": null,
    "enable_thinking": true
  }
}
```

Valid `freehand.provider` values: `default`, `vertex`, `openai-responses`, `anthropic`, `copilot`, `openai-chat`. Valid `freehand.effort` values: `low`, `medium`, `high`, `xhigh`, `max`.

`freehand.switch_on_limit` (`true` or `false`, default `true`) turns the automatic switch to the ChatGPT plan on or off when Gemini reaches its limit. See [When Gemini reaches its limit](models-and-lanes.md#when-gemini-reaches-its-limit).

The `freehand` status in `GET /api/settings/harness` also reports `active_connection` and `active_connection_name` (the FreeHand connection in use), `active_is_chatgpt` (`true` when that connection is the ChatGPT plan), `switch_on_limit`, and `chatgpt_plan` on each entry in `connections`.

### `POST /api/local/freehand/install-batteries`

Both this owner action and `POST /api/local/harnesses/install-batteries` set up FreeHand on the computer running Eva. They write six skills, five commands, a `pre_bash` hook and the Eva MCP connection. They preserve existing project trust and leave `auth.json` untouched. The result includes `ok`, `installed_files`, `written_count`, `updated_count`, `unchanged_count`, `config_updated`, `trusted_paths_added` (zero), `hooks_configured` and `mcp_configured`. The audit entry records the file count.

---

## Interactive questions

Feature flag: `questions`.

Coordinates structured clarifying question batches from `eva-harness` (`ask_user`), FreeHand MCP (`eva_ask_user`), OMP (`ask`, classic and HTML-form), and Claude Code (`AskUserQuestion`).

### `GET /api/questions`

Optional query parameters: `?dot_id=<id>&thread_id=<tid>`. Returns pending question batches:

```json
{
  "batches": [
    {
      "id": "qb_01example",
      "title": "Choose output format",
      "intro": "Pick one option before rendering.",
      "questions": [
        {
          "id": "q1",
          "header": "Format",
          "prompt": "Which format should I export?",
          "multi_select": false,
          "options": [
            { "id": "png", "label": "PNG image", "recommended": true },
            { "id": "glb", "label": "GLB 3D model", "recommended": false }
          ]
        }
      ]
    }
  ]
}
```

### `POST /api/questions/{id}/answer`

Submits the user's selections (or cancellation) to wake the waiting turn:

```json
{
  "cancelled": false,
  "answers": [
    { "question_id": "q1", "selected_ids": ["png"], "custom_text": null }
  ]
}
```

Returns `200 OK` with `{ "ok": true, "batch_id": "..." }`, or `404 Not Found` if the batch was already answered or expired.

---

## Safe artifacts

### `GET /api/files/artifact?path=<path>`

Authenticated file and image delivery route for Web Chat inline images and downloads. Protected by the bearer token and Cloudflare Zero Trust Access (when configured).

- **Root confinement**: rejects empty paths, NUL bytes, and `..` traversal before canonicalizing; canonical path must be an existing regular file under `<data_dir>/blender-workspace`, `<data_dir>/artifacts`, `<data_dir>/workspaces`, `<data_dir>/mcp-cache`, `<data_dir>/uploads`, a registered project folder, or the system temp directory.
- **Dotfile, secret, extension, and size checks**: rejects any relative component starting with `.`, denies secret filenames (`.env`, `*.env`, `secrets.env`, `auth.json`, `plugin-secrets.json`, `credentials.json`, `application_default_credentials.json`, `*.pem`, `*.key`, `*.p12`, `*.pfx`, `id_rsa*`, `id_ed25519*`), enforces a 25 MiB cap (`413 Payload Too Large`), and allows only explicit image (`png`, `jpg`, `jpeg`, `webp`, `gif`), `pdf`, `svg`, and attachment (`blend`, `glb`, `gltf`, `obj`, `stl`, `txt`, `md`, `json`, `csv`, `log`) extensions.
- **Response headers**: always sets `X-Content-Type-Options: nosniff` and `Cache-Control: no-store`. `.svg` is served with `Content-Security-Policy: sandbox` and `Content-Disposition: attachment`; non-inline attachments use `application/octet-stream` and `Content-Disposition: attachment`.

---

## Web Terminal

Feature flag: `terminal`. Configured under `[terminal]` in `eva.toml` (`enabled`, `max_sessions` default `4`, `idle_timeout_secs` default `1800`, `shell`, `default_cwd`, `allowed_cwd_roots`).

- `GET /api/local/terminal/presets` — returns the 10 built-in safe quick-command presets (`shell`, `freehand-login-chatgpt`, `freehand-login-anthropic`, `freehand-login-openai`, `freehand-login-copilot`, `freehand-login-vertex`, `freehand-status`, `freehand-doctor`, `eva-plugins-list`, `eva-doctor`).
- `GET /api/local/terminal/sessions` — lists active terminal sessions.
- `POST /api/local/terminal/sessions` — creates a PTY session (`{ "preset": "shell", "cwd": null, "cols": 120, "rows": 32 }`) and returns `{ "session": { ... }, "ws_url": "/ws/terminal/<id>", "ticket": "<single-use>", "ticket_ttl_secs": 15 }`.
- `DELETE /api/local/terminal/sessions/{id}` — terminates a session.
- `GET /ws/terminal/{id}` — WebSocket upgrade enforcing `Origin` == `Host` (anti-CSWSH) and Cloudflare Access (when configured). The client must send `{ "type": "auth", "ticket": "<ticket>" }` as the first text frame within 5 seconds; tickets are single-use with a 15-second TTL. Lifecycle events write `terminal_opened`, `terminal_attached`, `terminal_closed`, `terminal_expired`, and `terminal_rejected` to the audit log.

---

## Eva MCP server

Feature flag: `mcp_server`.

### `POST /api/local/mcp`

Authenticated Streamable HTTP Model Context Protocol (JSON-RPC 2.0) endpoint exposing Eva planning, workspace, question, checklist, web, memory, run, skill, artifact, and federated plugin tools: `eva_work_plan`, `eva_ask_user`, `eva_todo_update`, `eva_projects_list`, `eva_runs_list`, `eva_runs_start`, `eva_memory_search`, `eva_memory_remember`, `eva_memory_scope_list`, `eva_memory_scope_bind`, `eva_memory_record`, `eva_memory_rate`, `eva_spaces_save`, `eva_web_read`, `eva_web_search`, `eva_skills_list`, `eva_skills_read`, `eva_send_file`, `eva_plugins_list`, `eva_plugin_load`, and `eva_plugin_call`. Oversized tool outputs are automatically materialized cleanly.

---

## Messaging

Look for `chat_channels` in the health response. The [pairing and command guide](messaging.md) explains the owner checks. `GET /api/local/channels` returns the available assistants and projects, connection state and pairing steps. The response is private and must never be cached. Keep pairing links and webhook URLs out of logs.

The owner sends JSON to `POST /api/local/channels` to manage up to eight connections. A successful request returns the current state. Project IDs must be unique and point to visible local projects with existing folders outside a sandbox. Each account can use up to 32. Omit `project_ids` on new dedicated connections or pass an empty list for no projects.

| Operation | Fields |
| --- | --- |
| Add a dedicated bot | `kind` = `telegram`, `label`, `token`, `project_ids`, `confirm` = true |
| Confirm the private sender after pairing | `action` = `approve`, `id`, `peer_hint` from the current confirmation |
| Share an existing bot | `action` = `existing`, `expected_bot` and `expected_peer` from `existing_telegram`, `project_ids`, `confirm` = true |
| Add a WhatsApp Business number | `kind` = `whatsapp`, `label`, `token`, `phone_id`, `owner_number`, `app_secret`, `verify_token`, `project_ids`, `confirm` = true |
| Change project access | `action` = `projects`, `id`, original `expected_project_ids`, replacement `project_ids`, original `expected_show_progress` and new `show_progress` (both default to false). Counts require a linked project. |
| Remove one connection | `action` = `disconnect`, `id` |

For WhatsApp, only the separately returned loopback callback path handles the verification challenge and signed deliveries. Never expose the dashboard for this callback. Eva ignores other senders, duplicate deliveries, forwarded and group messages. Disconnecting stops queued replies. A request already delivered to a provider may finish.

## Plugin account management

Check `plugin_crud` for account management, `plugin_project_access` for project
access and `plugin_sharing_batch` for tool sharing.

- `POST /api/local/plugins/accounts` — add a named account for a catalogue service (stores secrets in the OS vault or owner-only `plugin-secrets.json` fallback, never returning secret values).
- `PUT /api/local/plugins/accounts/{account}` — update non-secret fields, harness enablement, or credentials on a saved account.
- `DELETE /api/local/plugins/accounts/{account}` — remove a saved account and delete its stored secrets.
- `POST /api/local/plugins/{account}/install` — an explicit local adapter download for one catalogue service. Send `{"service":"playwright","repair":false}` to install, or `repair:true` to replace an installed version. Connections and grants are unchanged. During new account creation send `install_adapter:true` only on an explicit install action when the service advertises `setup.installable`. The client must refresh the catalogue after success.
- `POST /api/local/plugins/accounts/{account}/test` — check account settings, stored credentials, and local launcher readiness.
- `GET /api/local/plugins/{account}/tools` — list tools offered by the account's MCP server and the saved access choices. OMP Work asks separately before use.
- `POST /api/local/plugins/{account}/tools` — update the account's stored per-tool allowlist.
- `POST /api/local/plugins/{account}/project` — grant or revoke access for one saved project. Send `{"project_id":"p_example","enabled":true}`. Other projects retain their settings.
- `POST /api/local/plugins/{account}/sharing` — send `expected` and `next` objects, each with the full `allowed_tools`, `omp_chat_tools` and `pi_chat_tools` arrays. Preserve any lists outside your edit. If another client changed the stored choices, reload them before asking the owner to review again.

---

## Session-scoped tool approvals

Feature flag: `session_tool_allows`.

Pending `harness_tool` approval cards for repeatable tools (plugin tools, concrete non-shell commands, `write_file`, `edit_file`, `send_file`) carry `session_allow_key` and `session_allow_label` inside `action_payload_json`. Broad shells, privileged/destructive binaries, and `start_workbench_run` omit these fields.

### Approving for the rest of a chat

Pass `"allow_session": true` (or `"scope": "session"`) on `POST /api/approvals/{id}/decide` with `"decision": "approve"`:

```http
POST /api/approvals/<id>/decide HTTP/1.1
Authorization: Bearer <token>
Content-Type: application/json

{ "decision": "approve", "allow_session": true }
```

Saves `(dot_id, thread_id, allow_key)` in SQLite (`chat_session_allows`), writes audit line `approval_session_allowed`, defaults `decision_note` to `"Allowed for this chat"`, and includes `"session_allowed": true`, `"session_allow_key"`, and `"session_allow_label"` in the response. Later turns in the same thread run matching calls without prompting; other threads still ask. Never bypasses unattended routines or read-only backup lanes.

### `GET /api/dots/{dot_id}/session-allows?thread_id=<tid>`

Lists active session allowances for that chat thread: `{ "allows": [{ "allow_key": "plugin:blender:execute_blender_code", "label": "Blender: execute_blender_code", "created_at": "..." }] }`.

### `DELETE /api/dots/{dot_id}/session-allows?thread_id=<tid>[&allow_key=<key>]`

Revokes one specific allowance (when `allow_key` is given) or clears all session allowances for that chat thread.

---

## Folder memory on another computer

### `POST /api/local/memory/paired-project`

When health lists `paired_project_memory`, the owner can check a paired computer's registered project by sending `machine` (its saved SSH name) and `folder` (its exact path). Eva returns the resolved `target` and optional `port`, the project location, whether a scope `exists`, its `enabled` and `auto_practices` settings, `entry_count` and a single-use `confirmation_id`. It returns no note text.

To save, send the same location with the reviewed confirmation ID and both booleans within `expires_in_seconds` (120 seconds). The remote helper checks that project and its settings again. If the review expires or state has changed, fetch a new review. This operation never enables local notes or creates a project. **Keep notes here** saves an independent local reference. See [Memory](memory.md#use-folder-memory-on-a-paired-computer).

## Memory on first start and after an upgrade

Eva reads optional `core_state_seed.json` and `archive_seed.json` in the Eva data folder when it first creates memory. Later starts keep the current preferences and archive, including deletions. This applies to existing installations too. A missing or malformed file is skipped.

### `POST /api/memory/import-seeds`

Use this authenticated action only when you want to apply those files again. It can replace an edited preference with the same key, replace an archive entry with the same source and topic, or bring back something you removed. Other entries stay in place. The response includes `imported_core_state` and `imported_archive` counts. A database write failure rolls the entire import back.

Older versions may read these files again on startup. Before downgrading, keep a backup and move any old seed files outside the Eva data folder.

## Persistent Work Sessions, Presets, and Chat Stop

Check for `work_sessions`, `chat_stop`, `model_connections` (API connections),
`agent_profiles` (agent sign-ins) and `omp_work_plugins` (OMP Work tools).

- `GET /api/local/presets` — returns secret-free OMP `modelPresets` & capabilities, FreeHand connections & existence-only readiness, live OS sandbox backend detection (`bubblewrap`, `seatbelt`, or `unavailable`), and `trust_modes` (see [Trust modes](#trust-modes)).
- The `eva:local` preset reports `ready: false` when Eva Native has no configured model for Work’s automatic selection. Named presets report their own availability. OMP and FreeHand report `installed` separately from their accounts. The built-in Claude Code and Codex default presets report whether the program is installed. None of these checks verifies billing.
  Concurrent requests share the OMP version and help checks, each limited to five seconds. Eva reuses the result for up to 30 seconds when the executable path, size and modification time match. Use `?fresh=1` to repeat these checks. Presets, account availability and trust modes are read on every request.
- `GET /api/local/work-hub` — returns aggregated `needs_you` items, projects (with `sandbox_enabled`, git branch/dirty status, and saved profile), and active/recent sessions.
  Each `needs_you` item carries `kind` (`approval` or `question`), `request_id`, `summary` (one plain line), and for approvals `command`, `path` and `reason`; for questions `method`, `fields`, `placeholder` and `secret`, so a list can act without opening the session.
- `GET /api/local/work-sessions` / `POST /api/local/work-sessions` — list or launch a persistent daemon-owned Work Session (`omp`, `freehand`, `claude`, `codex`, or `eva`). Enforces `eva-worklevel` ceilings (`403`) and per-project OS sandboxing fail-closed (`409 sandbox_unavailable`).
- Since 0.17.1 the list includes `has_more` when the 50-session window omits older rows. `progress` maps session IDs to `{done, total, current}` when a busy agent reports tasks. The current task name is optional and limited to 120 characters. Counts cover the returned sessions. Pending requests include all live sessions.
- `GET /api/local/work-sessions?activity=true` — refresh only `sessions`, `needs_you`, `progress`, `checked_at` and `has_more`. This skips project, sandbox and Git inspection. Use the full list when you need updated project settings or branch status.
- `GET /api/local/work-sessions/{id}` — returns session metadata, persisted events, pending approvals/questions, queued messages, and live todos.
- `GET /api/local/work-sessions/{id}/events?after=<seq>` — Bearer-authenticated SSE stream replaying persisted events after `seq` and streaming live updates (`text_delta`, `thinking_delta`, `tool_start`, `tool_update`, `tool_end`, `todo_update`, `queue_update`, `question`, `approval_request`, `proof`, `status`, `turn_end`, `error`).
- `POST /api/local/work-sessions/{id}/input` — submits `send`, `queue`, or `steer` input with optional idempotent `submission_id`.
- `DELETE /api/local/work-sessions/{id}/queue/{index}` — removes a queued message.
- `POST /api/local/work-sessions/{id}/interrupt` — aborts the active turn without ending the session.
- `POST /api/local/work-sessions/{id}/answer` — answer a pending question with its `request_id` and the response for that dialog, such as `answer` for text input.
- `POST /api/local/work-sessions/{id}/decide` — send the approval's `request_id` and a `decision` of `allow`, `allow_session` or `deny`. Offer `allow_session` only when the pending request supplies a `session_allow_key`. Eva answers OMP once and rechecks every subsequent call.
- `POST /api/local/work-sessions/{id}/end` — cleanly terminates the session.
- `POST /api/dots/{dot_id}/stop` — cancels an active streamed Chat turn on the server (`chat_stop`).

### Plugin tools in OMP Work

Check for `omp_work_plugins` before offering the picker. With owner access, call
`GET /api/local/work-sessions/omp-plugins?project_id=p_example` using a saved
project ID. Each entry in `accounts` contains `id`, `service`, `label`, `read_only`
and a `tools` array of exact names. An empty list includes a `reason`. This reads
saved sharing choices without retrieving credentials or starting plugin servers.
Live tool availability and read-only annotations are checked at launch.

Send the selected accounts and tools to `POST /api/local/work-sessions`. Replace
the example IDs with the saved project, model connection and plugin account IDs.

```json
{
  "project_id": "p_example",
  "harness": "omp",
  "model_connection": "shared:example",
  "preset": "default",
  "trust_mode": "strict",
  "advisor": false,
  "worktree": false,
  "omp_plugins": [
    { "account_id": "0123456789abcdef", "tools": ["get_scene_info"] }
  ]
}
```

Omit `omp_plugins` or send `[]` for no Eva plugins. A nonempty selection requires
an explicit API or local model connection, OMP and a saved project. Choose at
most four distinct accounts and 24 tools in total. A tool must be allowed for
that account, shared with OMP Chat and enabled for OMP in this project. The Eva
agent's policy still applies. See [Work requirements](work.md#choose-plugin-tools-for-omp-work).
The selected model receives tool descriptions, input schemas and approved text
results. Tool choices and approvals expire when the live session stops. They are
never restored on resume.

Use the Work `/decide` route above. The first call asks for approval. Session
approval applies only to routine reads by the same tool on the same account
for one owner. Sensitive operations and writes always require a decision.
A `400 omp_plugins_unavailable` means the requested selection was rejected.
A `409 omp_plugins_unavailable` during approval means access changed and the
call was denied. Refresh the choices and ask the owner to start a new session.
If OMP cannot confirm the exact tools at launch, Eva reports `409 driver_start_failed`.

### Agent sign-ins and chat destinations

Use the `agent_profiles` capability to detect this interface. The local owner can read `vendor_profiles` in `GET /api/local/model-connections`. Each row includes an opaque `id`, display `label`, `agent`, `existing`, `installed`, `ready`, `in_use`, `state`, `detail`, `billing` and `checked_at`. An OMP row includes its profile name. The optional `program_id` is a local installation comparison tag for the CLI. Never use it to start a program. Listing reports the last check and current lock state. The `chat_allowed` field reports whether the platform and current safety level permit this agent in Chat. Require both `ready` and `chat_allowed`. The server rechecks both at send time. Shared readers can be ready and in use together. An exclusive sign-in or edit temporarily sets `state` to `busy` and `ready` to false.

Send one JSON object with an `action` to `POST /api/local/agent-profiles`. The owner check applies to each request. Responses use `Cache-Control: no-store`. Keep the short-lived challenge and request ID on the sign-in screen only.

| Action | Additional fields | Result |
| --- | --- | --- |
| `add` | `agent` (codex, claude, omp, freehand or pi), `label`, optional `existing` or OMP `profile` | `profile` with a new ID. A named OMP profile links an existing sign-in. Pi requires a new profile. |
| `check` | `id` | Updated `profile`. Check `ready` before using it. |
| `remove` | `id` | `removed: true`. Leaves vendor files and chat history intact. |
| `sign_in` | New profile `id` and `method`. Codex accepts `browser` or `device`. Pi accepts only `device`. | `request_id`, `method`, `url`, `expires_in` in seconds and a `user_code` for device sign-in only. |
| `poll` or `cancel` | `request_id` from the same owner | `state` is `pending`, `cancelled` or `complete`. A completed request includes the checked profile. Expired requests return 410. |
| `models` | Checked Codex or Pi profile `id` | `models` with the model IDs reported by the selected agent. |
| `set_model` | Profile `id` and exact `model` from that list | Updated `profile`. Only Codex accepts an empty string to restore its default. |
| `prefer` | Profile `id` and boolean `enabled` | Updated `profile`. A Pi profile requires a selected model before it can become a default. |

For a Work session send the exact profile ID as `model_connection` with its matching harness and the default preset. Pi profiles support Chat only. See [agent requirements](agent-sign-ins.md).

**Pi device sign-in** requires the `pi_chat_signin` capability and Pi 1.10.0 on macOS or Linux. Create a profile with `agent` set to `pi` and a display label. Omit `existing` and `profile`. Offer device sign-in only when `can_sign_in` is true. Pi uses its own [ChatGPT plan sign-in](https://docs.pi.dev/latest/subscriptions#chatgpt-plan) in a private folder. The owner has up to ten minutes to complete the device step. A status check alone cannot activate a new or cancelled profile.

Pi verifies the profile, not the signed-in person. The `openai-codex` provider must report a ready OAuth sign-in. A verified profile has `ready` set to true and `chat_allowed` stays false until the owner selects a model. Choose a new profile to change accounts. Each turn checks the sign-in and the exact model again. Use the profile ID explicitly with `chat_engine` and `route.agent` both set to `pi`. Pi rejects `default`. The named profile runs without shell, file tools or plugins. Eva sends the reply after Pi confirms the selected provider and model. A failed request stops without trying another account.

For Chat use `POST /api/dots/{id}/chat/routed` or the streaming variant `/chat/routed/stream`. Provide `X-Eva-Latest-Message-Id` with the last saved message ID for this thread (0 if empty). Include the usual `message`, `thread_id` and `chat_engine` fields and a `route` object. Set `route.agent` to the same engine, `route.profile_id` to the exact profile ID or `default`, and `route.confirm_history` to a boolean. Only set it to true after the user has reviewed a change of destination.

A stale conversation, missing confirmation or oversized transfer stops before saving the question. Preserve the draft for `chat_changed` or `chat_route`, including an error event on a stream. Refresh the conversation and ask the user to review it again. A routed client must never retry through the legacy endpoint. The server rejects unqualified messages on a thread whose last question selected a named account.

### Named model connections

All routes below require the same bearer and owner checks as Work. Use JSON
objects with exactly the listed fields. Account labels are for display. Send
the ID returned by Eva when choosing the account. Keep keys and codes out of
query strings, logs and message text.

When adding an account with `set_default: true`, pass the opaque `defaults_revision`
from `GET /api/local/model-router` as `expected_defaults` to
`POST /api/local/model-router/provider` or `POST /api/local/model-connections/authorize`.
The router also reports `has_agent_defaults` for local per-agent choices. If
the revision is null, save with `set_default: false` and review defaults later.
On a mismatch the provider save or sign-in completion succeeds with
`defaults_changed: true` and keeps the current routing choices. Older clients
that omit the revision still get this check from the start of browser sign-in.

To save another model on an existing API account, send `label`, `model` and
`reasoning_effort` as strings to `POST /api/local/model-router/provider/{id}/models`.
Use the original account ID. The request creates a choice without another key
or provider call. It leaves the current default alone. A `201` response includes
`id`, `account_id`, `preset_id`, `label`, `model` and `reasoning_effort`.
Use the new `id` to choose that model in a supported agent. The same model and
effort can be saved on a different account with a different label.

An invalid model or effort returns `400`. A missing account returns `404`.
A `409` indicates `duplicate_label`, `duplicate_model` or `account_unavailable`.
To remove a saved choice, send `DELETE /api/local/model-router/provider/{id}`
with the choice ID. This leaves its account and other models in place.
Removing the original account first returns `409 models_attached`.

To look up a public model, send `{}` to `POST /api/local/model-router/openrouter/models`. The owner’s request fetches a bounded public list at a fixed address. It accepts no provider credentials, URLs or search terms. Filter the results locally.

`GET /api/local/model-connections` and `GET /api/local/presets` include two optional booleans. `native_default_configured` covers the built-in agent’s own enabled model routes in Chat. Saved API accounts require their own selection. `native_work_configured` covers the automatic Work preset, including a selected default account. Both describe configuration without contacting a model. A server outage can still be retried. Older daemons may omit these fields. The browser prevents a start or send when the selected route is known to be empty. Direct Work API clients can still create an offline session.

| Method and path under `/api/local/model-connections` | Input and result |
| --- | --- |
| `GET` | Lists `model_connections` and `connection_support` for OMP and FreeHand, also included in `GET /api/local/presets` when available. `ready` means configured with no known vault read failure in this process. Listing does not query the vault or the provider. Use `check` to verify a key. |
| `POST` | `label` and `api_key`. Checks the provider, saves the new connection and returns its `id`. |
| `POST /{id}/check` | Empty body or `{}`. Checks the credential with the provider. |
| `POST /{id}/reconnect` | `api_key`. Replaces the credential for a managed account after checking it. |
| `DELETE /{id}` | Empty body or `{}`. Removes a managed account. |
| `POST /authorize` | `label` for a free account or `id` to reconnect. For a chosen OpenRouter model, send `label`, `model`, `reasoning_effort` and `set_default` together, with optional `expected_defaults`. Returns `url`, `request_id` and `expires_in` in seconds. |
| `POST /complete` | `request_id` and the one-time `code` from OpenRouter. The same owner must finish the attempt. The model and defaults from authorization cannot be changed here. |
| `POST /cancel` | `request_id`. Discards an unfinished sign-in. A restart also discards pending sign-ins. |

On `POST /api/local/work-sessions`, pass `model_connection` with the exact ID,
or an empty string to select the agent's default. An omitted value inherits the
project's saved connection only for the same agent. Resume uses the original
session's ID. Clients should check for support before sending a named choice to
an older server. See [requirements and recovery](model-connections.md).

### Trust modes

`GET /api/local/presets` lists the trust modes with whether this computer's safety level allows them. `reason` is present only when `allowed` is `false`. At the Safe level:

```json
"trust_modes": [
  { "id": "strict", "label": "Ask for everything", "description": "Asks before every change and command.", "allowed": true },
  { "id": "ask", "label": "Ask for changes", "description": "Runs tests and reads on its own. Asks before edits and other commands.", "allowed": false, "reason": "Needs the Balanced level. This computer is at the Safe level. Raise it at the computer with: eva level balanced" },
  { "id": "experienced_engineer", "label": "Experienced engineer", "description": "Works on its own inside the project. Asks before pushing, deleting, installing, network writes, secrets, or anything outside the project.", "allowed": false, "reason": "Needs the Balanced level. This computer is at the Safe level. Raise it at the computer with: eva level balanced" }
]
```

`ask` and `experienced_engineer` need Balanced; `strict` works at every level. A new session without `trust_mode` uses the project's saved profile, else `experienced_engineer` at Balanced and Turbo and `strict` at Safe. See [docs/safety.md](safety.md#work-session-policy-engine) for what each mode asks about.

### Approval requests

`approval_request` events and the `pending_approvals` of a session carry, next to `title` and `detail` (OMP's dialog text, unchanged):

- `command` — the bare shell command for shell tools, without OMP's `Command:` prefix and notes; several lines are kept. `null` for other tools.
- `path` — the file an edit or write touches. `null` when there is none.
- `summary` — one plain line, such as ``Run `cargo test` ``, `Edit notes.py` or `Write src/lib.rs`.
- `reason` — why Eva asks; `irreversible: true` when the step cannot be undone and asks every time.

```json
{
  "request_id": "ui-7",
  "tool_name": "bash",
  "title": "Allow tool: bash\nCommand: git push origin main",
  "detail": "Command: git push origin main",
  "command": "git push origin main",
  "path": null,
  "summary": "Run `git push origin main`",
  "options": ["Approve Once", "Approve bash for this session", "Deny"],
  "irreversible": false,
  "reason": "Pushing to a remote repository needs your approval."
}
```

---

## FreeHand Connection Switcher and Remote Callback Relay

Feature flags: `freehand_connection_switch`, `freehand_callback_relay`.

- `POST /api/local/freehand/connection` — atomically switches `$FREEHAND_HOME/config.json` under `config.lock`, clears all 12 stale provider-specific keys, and invalidates stale saved ACP sessions. Accepts `{ "connection": "<id-or-name-or-provider>", "model": "<optional>" }`. `chatgpt`, `openai` and `openai-responses` select FreeHand's own ChatGPT plan connection, and a new one is made only when none exists. A model is written only when `model` is given. The response adds `active_connection_name`, `active_is_chatgpt` and `switch_on_limit`.
- `POST /api/local/freehand/callback-relay` — SSRF-proof loopback relay accepting `{ "callback_url": "http://127.0.0.1:<port>/auth/callback?..." }`. Validates scheme (`http`), host (`127.0.0.1` only), port (`1024..=65535`), exact path `/auth/callback`, and absence of credentials or redirects; forwards the GET locally and returns `{ "ok": true, "status": <http_status> }` without logging or echoing query parameters.

---

## Proof Ledger

Feature flag: `proofs`.

- `GET /api/local/proofs` — returns merged proof records from SQLite and `proof.json` bundles produced by `wb run --proof-verify`, bound to `candidate_sha`, with `status` strictly one of `verified`, `unproven`, or `failed`.
- `POST /api/local/proofs` — records a structured proof bundle into SQLite (`proofs` table) and optionally links it to a Work Session or factory run.
