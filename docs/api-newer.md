# Newer Daemon API Routes and Feature Flags

This page lists the daemon routes for the safety level, code factories, looking at a folder, the unified routines list, projects, phone pairing, the model order, the run route, harness and FreeHand settings, interactive questions, safe artifacts, Web Terminal, the Eva MCP server, plugin account management, session-scoped tool approvals, speech for the message box, and the feature flags apps read at start.

Every route below except `GET /api/health` and `POST /api/pair/claim` requires the sign-in bearer token (`Authorization: Bearer <token>`) and enforces Cloudflare Zero Trust Access when configured.

A request that changes Eva is refused with `403` and the code `started_by_an_agent` when one of her agents started the program that sends it, also with a valid token, on the local socket and on the project pipe of Windows. The same code comes when that program has ended before Eva could look, or when it is on this computer and Eva cannot see which one it is. Reading stays open, except `GET /api/local/phone/pair`. So do `POST /api/local/mcp`, `/api/local/mcp/chat`, `/api/local/mcp/chat/own-memory`, `/api/evidence/check`, `/api/wb/launch`, `/api/runs/{id}/reply`, `/api/memory/patch` and `/api/spaces`, which Eva's own tools for agents use. Eva finds that program herself on macOS, Linux and Windows. `GET /api/local/caller`, on the local socket or with the token, returns `{"agent": true}`, `false`, or `null` when Eva cannot tell. See [Only a person changes Eva](safety.md#only-a-person-changes-eva).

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
  "version": "0.31.0",
  "status": "ok",
  "features": [
    "chat_stream",
    "bearer_auth",
    "approvals_list",
    "today",
    "turn_activity",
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
    "other_evas",
    "models",
    "templates",
    "personal_templates",
    "sessions",
    "custom_mcp",
    "makers",
    "projects",
    "work_level",
    "phone_pairing",
    "model_menu",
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
    "plugin_project_access",
    "session_tool_allows",
    "work_sessions",
    "omp_work_plugins",
    "model_connections",
    "chat_stop",
    "freehand_connection_switch",
    "freehand_callback_relay",
    "proofs",
    "doctor_repair"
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
- `machines` — other computers under `/api/local/machines`. Adding, naming and removing them is under `/api/local/computers`. See [Other computers](#other-computers).
- `other_evas` — the Eva on another computer under `/api/local/other-evas`. See [Another Eva](#another-eva).
- `models` — local and configured models under `/api/local/models`.
- `templates` — template gallery routes under `/api/local/templates` (also advertised as `"templates": true` at the top level of `GET /api/health`).
- `personal_templates` — [save, duplicate, edit or remove a personal template](#personal-templates).
- `sessions` — coding session routes under `/api/local/sessions` (also advertised as `"sessions": true` at the top level of `GET /api/health`).
- `custom_mcp` — custom MCP server registry and sandbox validation routes under `/api/local/mcp-servers` (also advertised as `"custom_mcp": true` at the top level of `GET /api/health`).
- `projects` — projects (folders that chats belong to) under `/api/local/projects`, the folder picker at `GET /api/local/folders`, `project_id` on chats, and `PATCH /api/dots/{id}/threads/{thread_id}`. See [Projects](#projects).
- `makers` — Stage 7 built-in routes for new skills and tool servers under `/api/local/makers` (also advertised as `"makers": true` at the top level of `GET /api/health`).
- `phone_pairing` — connecting the iPhone app with a one-time code: `/api/local/phone/pair`, `/api/local/phone/addresses` and the token-free `POST /api/pair/claim`. See [Phone pairing](#phone-pairing). An app that does not find it tells the user this Eva is too old.
- `run_route` — who does the work for new runs at `GET`/`PUT /api/workbench/route`. See [Run route](#run-route).
- `run_route_first_pick` — `PUT /api/workbench/route` also accepts `default_profile` (Eva's first pick), and `GET` answers `default_profile_source` and `can_set_default_profile`. See [Run route](#run-route).
- `run_start` — `GET /api/workbench/route` answers `run_folders` and `run_profile`, and `POST /api/wb/launch` holds a run to those folders. An app shows a "new run" form only when it finds this flag. See [Starting a run](#starting-a-run).
- `run_reply` — answering a run that waits at `POST /api/runs/{id}/reply`, and `plan` on `GET /api/runs/{id}`. See [Replying to a run](#replying-to-a-run).
- `run_approval_changes` — a chat's approval card for starting a run names the folder and agent it would use (`run` in `action_payload_json`), and `POST /api/approvals/{id}/decide` takes a changed folder and agent as `overrides`. See [Approving a run with another folder or agent](#approving-a-run-with-another-folder-or-agent).
- `model_menu` — the models of every account for Chat and Work. See [Menu of models](#menu-of-models).
- `model_order` — the order of the models Eva uses for chat, changeable while she runs, at `GET`/`PUT`/`DELETE /api/models/order`. See [Model order](#model-order).
- `work_level` — the computer's safety level at `GET`/`PUT /api/local/work-level`, `effective_level` on factories, and `409 above_work_level` refusals.
- `doctor_repair` — repairs for the health checks at `POST /api/local/doctor/repair`. See [Health checks and repairs](#health-checks-and-repairs).
- `freehand` — live chat harness/mode switching, connected agent probing, Workbench run options, and FreeHand battery installation at `GET`/`PUT /api/settings/harness` and `POST /api/local/freehand/install-batteries`. See [Harness and FreeHand settings](#harness-and-freehand-settings).
- `questions` — structured clarifying question prompts in Web Chat at `GET /api/questions` and `POST /api/questions/{id}/answer`. See [Interactive questions](#interactive-questions).
- `terminal` — interactive pure-Rust PTY Web Terminal REST and WebSocket routes at `/api/local/terminal/*` and `GET /ws/terminal/{id}`. See [Web Terminal](#web-terminal).
- `mcp_server` — authenticated Streamable HTTP MCP server at `POST /api/local/mcp`. See [Eva MCP server](#eva-mcp-server).
- `plugin_crud` — inline plugin account creation, editing, deletion, readiness testing, and what each app may do, under `/api/local/plugins/*`. See [Plugin account management](#plugin-account-management).
- `plugin_project_access` — update [saved project access](#plugin-account-management) for a plugin account.
- `omp_work_plugins` — select [plugin tools for one OMP Work session](#plugin-tools-in-omp-work).
- `session_tool_allows` — thread-scoped **Allow this kind for the session** approvals in Chat (`allow_session: true` on `POST /api/approvals/{id}/decide`) and `GET`/`DELETE /api/dots/{dot_id}/session-allows`. See [Session-scoped tool approvals](#session-scoped-tool-approvals).

- `native_project_tools`, `native_project_access` and `native_work_tools` cover Native project actions, permission review and tool-enabled Work.
- `own_skills` covers the skills that Eva Native wrote for itself, through `/api/own-skills`.
- `native_agent_routes`, `agent_suggestions`, `device_readiness` and `vertex_accounts` cover reviewed backup and worker models, drafts, permission checks and Google Cloud accounts. See [Agent workspaces](#agent-workspaces).

---

## Other computers

The [guide](machines.md#adding-a-computer) describes what an owner sees. These routes take the sign-in token and work only from a page on the computer that runs Eva. `GET /api/local/machines` lists the saved computers with `system`, `os`, `eva_version` and `last_check`, with `now_at` when the computer answers at another address than the saved one, and with `repair` after a failed check: `text` says what is wrong and what to do, `command` does it in a terminal, and `yours` is false while Eva only waits for the computer to come back. A failed check carries `error` and, when OpenSSH gave a reason, a `cause`: `no_ssh`, `no_answer`, `ssh_off`, `name_not_found`, `sign_in`, `new_key`, `changed_key`, `paused` or `other`.

- `POST /api/local/computers/connect` takes one step of the sign-in: `address` (`gpu-box`, `user@gpu-box:2222` or `ssh://user@gpu-box:2222`), and optionally `user`, `name`, `confirmed`, `password`, `line`, `again`, `yes` and `pasted`. The answer has `state`, `text` and `target`, and `steps` when there is more than one thing to do. A new computer is saved only after a key has worked, so each request repeats what was sent before. For a saved computer the host key that you confirmed is kept.
  - `new_key` has the `fingerprint` and the `command` that shows it there. When a line will be needed anyway, it has the `line` as well, which shows the fingerprint there too. Send the same request with `confirmed` set to that fingerprint.
  - `sign_in` and `wrong_password` have the `user`. Send the request with `password`. It is tried once.
  - `add_key` means that a sign-in works already. `text` is the question, and `through` names the other computer that would help. Send the same request with `yes` set to the `stamp` of the question. Another way or another host key is another question with another stamp.
  - `line` has a `line` to paste on the computer `on`, in the program `program`. `carry` says how the line gets there, and `later` what else can be wrong when nothing happens. `"line": true` asks for it. `"pasted": true` looks only whether it has worked, and answers `line` again until then.
  - `changed_key`, `no_answer`, `ssh_off`, `name_not_found`, `no_ssh`, `paused` and `failed` end the attempt. `connected` has the saved `machine`.
  - `"again": true` signs in again to a computer that is saved under this `address`.
- `POST /api/local/computers/look` lists names from the person's own SSH settings and from Tailscale on this computer. It asks no other computer.
- `POST /api/local/computers/together` with `{}` looks which computers can sign in to each other and changes nothing. The answer has `here`, `computers` (`name`, and `why` when one cannot be used, with a `command` that helps), `links` (`from`, `to`, `way`: `works`, `missing` or `cannot`, `why`, `line`), `means` (what the yes means) and a `stamp`. The same request with that `stamp` makes the missing ones and answers in the same form. HTTP 409 with the code `changed` means that the list is older than ten minutes or no longer the last one.
- `POST /api/local/computers/rename` takes `target` and `name`.
- `POST /api/local/computers/remove` takes `target` and `key`. With `"key": true` Eva takes its key off that computer first. If that fails, `note` says so and the computer is removed here all the same.

---

## Search

`POST /api/search` with `{"q": "…"}`: every word stands in the title or in one message. The answer has `found` (`kind`, `agent`, `id`, `title`, `project`, `archived`, `at`, and with a message `by`, `line` and `message_id`), at most 40, and `more`. What tools printed and a model thought is not looked through, and stored secrets do not appear.

## Another Eva

The [guide](machines.md#another-eva-on-a-saved-computer) describes what an owner sees. These routes work on the owner-only local socket and with the sign-in token.

- `GET /api/local/overview` answers what this Eva has, in the format `eva-overview-2`. `eva overview --json` prints it.
- `GET /api/local/other-evas` lists the computers that have answered before, with the last answer, `answered_at`, `problem`, `address`, `system`, `nicknames`, `chats` (`{"needs_you", "rows"}`, or `null` for an Eva that names only sessions), `no_work` (the reason a Windows host lacks a local Work channel, or `null`) and `free_work` (the [choice for that computer](safety.md#working-freely-on-another-computer), as in `GET /api/asking-off`). `groups` has the `order` of the side bar and what is `folded`. It asks no computer. With `?seen=<version>` the answer waits up to 25 seconds until something is new, and Eva keeps up with the computers meanwhile. With `?mine=<mark>` it also has `here`, the list of this computer, when that is new: `mark`, `rows` (chats and Work sessions, `more` counts those left out, `&every=true` has all), `asks` (what waits for somebody: `kind`, `agent`, `id`, `title`, `text`), `archived` and `used`, the pages that have a menu entry by now.
- `PUT /api/local/hub` keeps `{"order": […], "folded": […]}` for all pages.
- `POST /api/local/hub/names` finds the names of computers in a message: `{"text", "agent", "native", "pasted": [[from, to]], "without": ["name"]}`. The answer has `marks` (`at`, `word`, `name`, `id`, `sure`, `reach`) and `linked`, the text with a link for each sure one. Places are counted in UTF-16 units.
- `PUT /api/local/other-evas/{name}/names` takes `{"nicknames": ["…"]}`, up to three in the place of those before, or `{"always": "…"}` for a plain word that always means this computer.
- `POST /api/local/other-evas/{name}` asks one computer now. With `{"soft": true}` it returns an answer or failure of the last three minutes again, and refuses a computer that has never answered. `DELETE` stops showing it.
- `POST /api/local/other-evas/{name}/act` takes `{"do": "routine_on" | "routine_off" | "routine_run" | "session_stop", "id": "…"}`. The id must be in the last answer.
- `POST /api/local/other-evas/{name}/copy` takes `{"from": "here" | "there", "agent": "…"}` and answers a review with a `stamp`. The same request with that `stamp` copies the agent. With the sign-in token it works only from a page on the computer that runs Eva.
- `POST /api/local/other-evas/{name}/look` asks one question that changes nothing there: `{"do": "sessions_find"}` with `harness`, `words`, `project`, `before` and `limit`, `{"do": "session_history", "id": "…"}` with `before` and `limit`, or `{"do": "screen_text", "id": "…"}` with an id from the last answer. `409` with the code `terminal_off` says that the terminal is switched off at one of the two computers.
- `POST /api/local/other-evas/{name}/work` sends one request for work there: `{"do": …}` with `work_options`, `session_start`, `session_continue`, `session_say`, `session_read`, `session_answer`, `session_interrupt`, `chats_list`, `chat_read`, `chat_places`, `chat_say`, `chat_answer`, `chat_stop`, `run_ask` or `run`. A chat is named by its `agent` and `id`. `chat_places` (`{"do": "chat_places", "agent": "…"}`, advertised as `chat_place` in `Overview::can` and allowed via the sign-in token on Windows too) lists visible projects (`id`, `name`, `folder`, `changes`, `why`) and `usual` for a new chat; `chat_say` with `"id": null` takes an optional `"project"` (`""` for no project, a project id, or omitted for older askers, which get no project). An up-to-date Windows computer advertises `work`, `run` and `work_whole` while its local Work pipe is available. If Windows lacks this channel, requesting sessions or commands returns `409` with code `not_on_windows`. Single commands run through Windows PowerShell there. What starts something carries a `ticket` of 32 hexadecimal digits, and the same ticket does it only once. `run_ask` runs nothing: it answers what the rules there say about a command (`free`, `asks` or `refused`). A `run` or `run_ask` that needs a yes answers with a reason and a `stamp`. The command goes with that `stamp` and `"yes": true`. A `stamp` counts once, for five minutes, for the same command in the same folder with the same reasons. A step in the `waiting` of `session_read` that says `"cut": true` is not in there as a whole, and `session_answer` then takes only `deny` for it. The code for an `allow` is `not_shown`. It needs the owner's sign-in. See [Work on your other computers](other-computers.md).
- `POST /api/local/other-eva` is the receiving side. `eva other-eva` passes on what arrives over SSH. Reading or receiving an agent or reading a screen needs the local Unix socket. Work and single commands need the local Unix socket or the [Windows Work pipe](other-computers.md#windows). Chats also accept the sign-in token. Everywhere else the code is `only_by_command`. A request that says `"freely": true` comes from an Eva whose owner made [the choice there](safety.md#working-freely-on-another-computer). Without that word everything asks as usual, whatever the choice here is. When the choice here is off, the code is `asks_first`, nothing is done, and the other side sends the request again without that word, after it asked its owner. `{"do": "ask_again"}` says that the owner took the choice back there: every session here that another Eva started asks again.

### Open the Eva of another computer

The [guide](machines.md#open-the-eva-of-another-computer) describes what an owner sees, and [Safety](safety.md#the-eva-of-another-computer) what this means.

- `GET /api/local/open-eva` lists the saved computers as `{"here": true, "computers": [{"name", "address", "door", "answered"}]}`. It asks no computer. `door` is `idle`, `open`, `stopped` (the computer answers, its Eva does not) or `away`. `answered` is the result of the last check, or `null`. `here` is false for a page that did not come from this Eva's own port.
- `POST /api/local/open-eva` takes `{"name": "…"}` and answers `{"name", "url"}`. The `url` works once, for two minutes. It has the form `http://127.0.0.1:<port>/app/#pair=<code>&at=<name>&home=<this Eva>`.
- `POST /api/local/open-eva/start` takes `{"name": "…"}` and runs `eva service start` there.

Both `POST` routes work only for a page on this computer that came from this Eva: a direct loopback connection, a matching local `Host` and `Origin`, and `Sec-Fetch-Site: same-origin`. Everything else gets `403` with the code `local_desktop`. When the other Eva cannot be opened, the answer is `409` with a sentence in `error` and a `code` such as `not_running`, `not_reachable`, `not_signed_in`, `no_eva`, `too_old`, `no_token`, `own_address` or `closed`.

---

## Agent workspaces

See the [desktop guide](agent-workspaces.md) for user workflows, supported agents and limitations. The authenticated app reads `GET /api/agents` for the agent roster, current revisions, display options and registered machines. `GET /api/market` returns the built-in and locally installed skill catalog and kits. Neither read starts a browser, installs a skill or opens an SSH connection.

The following POST routes are for the local desktop. They check the signed-in user and require a direct loopback connection with a matching local Host and Origin, `Sec-Fetch-Site: same-origin` and `X-Eva-Agent: active`. Forwarded and mobile requests are refused. Send JSON and keep the data local. Use the planner for integrations that only need to propose a job.

| POST path | Purpose |
| --- | --- |
| `/api/agents` | Create or save a profile. Supply `name`, `role`, `instructions`, `read_only`, `archived` and `options`. `options.internet: false` leaves out the web tools, `live_lookup` and `start_workbench_run`; when it is missing, the agent may use the internet, except a new one with `read_only: true`. Send the current `id` and `revision` when editing. A save replaces the options, invalidates the old screen and can pause routines. Full access requires explicit confirmation. Omit `memory` to preserve the notebook. |
| `/api/agents/{id}/memory` | Read the revision and private notebook. A profile save can include `memory.preferences` and `memory.facts` with limits of 1,375 and 2,200 characters. |
| `/api/agents/{id}/history` | Search with `project` and `query` or read a matching `message`. This is a local review. A model's opt-in history tool has a separate, smaller result limit. |
| `/api/agents/{id}/suggestions` | Use `op: list` or `op: dismiss` with `ids`. Accepting a proposal goes through the existing editor, skill installer or Work review. Listing a proposal never applies it. `op: list` with a `message` ID returns the setup card of that reply, also after it was used. `op: apply` with `id` carries out a setup that the owner reviewed. Send the card's `preview.was` as `was`. A routine that reads websites uses the agent's own browser unless the setup says `browser: my_chrome`; `preview.browser` is what the card proposes. Eva refuses with nothing changed when the saved text is no longer the one the card showed. |
| `/api/own-skills` | Skills that Eva Native wrote. `GET` returns `mode`, each agent with its `skills`, and the waiting `drafts`. With `message` or `session` it returns the `changes` made there, with `change` one change with its text before and after, with `agent` and `skill` one skill with its files and history. `POST` takes `op`: `undo`, `accept` or `discard` with an `id`, `lock`, `unlock`, `put_away` or `bring_back` with `agent` and `skill`, or `mode` with `on`, `ask` or `off`. A step that is no longer possible gets 409 with the reason in `error`. Only the owner can use it. |
| `/api/agents/setup` | What agents and routines still need. `GET` returns `agents` and `routines` by ID with `missing` in words and `steps`: `kind` is `sign_in`, `connect`, `chrome`, `chrome_site` or `first_run`, `state` is `open`, `done` or `failed`. A `chrome` step has `next` while something is missing: `share`, `open`, `update`, `switch`, `connect` or `choose`. A routine also has `sites`, `browser` (`own`, `my_chrome` or `ended`) and `waits` while a step holds its schedule. `has_chrome` says whether Eva can connect to a Chrome on this computer. `POST` works only on the computer running Eva. `op: sign_in` with `agent` lets that agent keep sign-ins and returns its `revision` for the `sign_in` of its screen. `op: check` looks again for missing apps. `op: discuss` with `agent` and `routine` returns the chat to change it in. `op: chrome` connects to the owner's Chrome, which asks them to allow it. `op: chrome_sites` with `routine` does the same, opens the websites of that routine there and notes whether each still asks for a sign-in. `op: browser` with `routine` and `browser` chooses where it reads, and `ended` stops reading in Chrome. |
| `/api/agents/usage` | Request `days` of 7, 30 or 90 and optionally `agent`. Daily UTC counts cover measured Native requests and skill reads. A missing provider usage report does not imply free tokens. |
| `/api/agents/project-files` | List a registered `project` and optional `path` array of directory names, or preview a `file` there. This is read-only. Links, protected names and unsupported previews are skipped or rejected. |
| `/api/agents/readiness` | `op` is `status`, `screen`, `read` or `write`. Supply the registered `project` for either project check. Only `write` with `confirmed: true` tries a temporary file there. |
| `/api/agents/vertex` | Use `action` of `status`, `check`, `save` or `remove`. Check verifies the existing Google sign-in. Save takes a `target` with project, location, model and effort. Remove uses the saved `id`. No OAuth codes or keys belong in these requests. |
| `/api/market` | `op` supports `browse`, `search`, `review`, `paste`, `inspect`, `install`, `health` and `remove`. Installation requires a current review token, digest and acknowledgement. Removal checks the digest and assignment stamp. The installer accepts documents only. `find` with `query` searches the collections and both hubs and returns up to six checked `items` and `problems`. `found` with an item's `id` returns the same preview as `review`. `add` with `id` and `to` (`{"agent":"eva"}` or `{"project":"p_example"}`) installs it and gives it to them, unless `serious` is set. `take` with the same fields takes it back. `holders` with `ids` says who has them. |
| `/api/agents/screen-setup` | `op: check` inspects a registered SSH target. A confirmed `install` rechecks the target, platform, version and previous helper before updating the separate on-demand helper. The answer has `fits` when the helper there understands this Eva, `installable` when Eva may install or update it, and `replaceable` for one that Eva did not install. That one needs `replace: true`, and the old file is kept as `eva-d.old`. `op: browser` with `target` asks the helper on a Mac for its small browser, and `get: true` lets that Mac download it. The answer is that of `/api/local/small-browser`, or `null` from an older helper. |
| `/api/agents/{id}/screen` | `op` supports `status`, `open`, `start`, `sign_in`, `signed_in`, `watch`, `look`, `frame`, `input`, `grant`, `take`, `leave`, `help` and `stop`. `sign_in` and `signed_in` take `sites`, a list of up to eight host names or web addresses. `sign_in` opens them in the agent's sign-in window, the first one in front, and can be sent again while the window is open. `signed_in` closes the window and opens each site in the agent's own browser to see whether it still asks, which can take a minute. Both answer with `active`, `signing_in` and `sites`: one object per site with `site`, `host`, `state`, `note` and `checked_at`. `state` is `open`, `signed_in`, `asks`, `unknown` or `refused`. Without `sites` they use the ones Eva knows. `status` of a closed screen lists those too, with the state `new` for a site that only a routine names. `help` lets the person use the screen while the agent waits for a [check for robots](safety.md#an-agents-own-browser); it answers like `status` with `helping: true`. Use the current revision, session and thread as applicable. `open` with a `thread` is the one press of a person: it turns the private browser on if the agent has no screen, starts it if it is closed, gives that chat control and answers like `status` with the `revision` of the agent. When something has to be fetched before, it changes nothing and answers with `first`: `text`, `megabytes` and the fields of `/api/local/small-browser`. `watch` keeps the answer open and sends one JSON object per line: tabs and page state, new pictures, the step that waits for approval, `restarted` with a sentence when the browser had to be started again, and `ended` when the session changes, with `why` when the screen closed by itself. Set `sharp` for pictures at twice the size. Send `look` about every 10 seconds while someone watches. Without it the chat can do nothing on the screen after about 35 seconds, and the grant ends after three minutes. Send `leave` when the page closes: a running answer keeps its grant for those three minutes, and so does `back: true`, for a page that may only be loading again. `frame` returns a single picture; supply the previous `frame_id` to skip retransmitting identical pixels. `take` is for a person who takes over: it revokes the chat grant at once. |
| `/api/local/watch/remote` | Supply a saved SSH `target`, a `folder` below the remote home and an `action`. Start with `op: list`. `preview` and `presets` check the folder key. `start`, `send` and `interrupt` require explicit confirmation and a current stamp. The helper accepts structured operations only. |

For a direct Native Chat, `X-Eva-Agent-Revision` pins the profile. The desktop can request `X-Eva-Project-Access` of `strict`, `ask`, `edits`, `smart` or `full` within the saved policy. When nobody chose a mode, `usual` selects `smart` within the saved policy. The compatibility field `untested_models` is empty. Only a reviewed request with the current primary model and `X-Eva-Agent-Routing: reviewed` can use its saved alternates. A stale selection needs fresh review. Existing messages keep their saved destination.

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
| `open_work` | Up to six open Work sessions with tasks or requests. Each has `session_id`, `project_name`, `harness`, `status` and `left`, in the shape of [What is left](#what-is-left-handovers-and-work-copies). Task names come from the agent. Null when the read failed. |
| `routine_runs` | The five newest custom routine runs with `id`, `name` and `outcome` (`running`, `done`, `failed` and so on), newest first. Null when custom routines are off. |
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
- `raise_commands` holds only the levels above the current one: the command to run at the computer. When this Eva does not use the default data folder, the command names it, for example `EVA_HOME=/home/user/eva-test eva level turbo`. The project list of `GET /api/local/work-sessions` has the same field in `work_level`.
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

The terminal's `eva chat --allow` / `eva run --allow` choices are checked by the `eva` command itself (there is no HTTP route for them): `files` needs Balanced and `all` needs Turbo. So is `--ask`: `smart` and `changes` need Balanced. `eva chat` sends the choice as the header `X-Eva-Project-Access`, and Eva takes it down herself at Safe.

---

## Health checks and repairs

`GET /api/health` answers `settings` with a `state`: `ok`, `last-good` (Eva started with the last settings that worked because `eva.toml` is broken), `broken` (the file broke while Eva was running) or `restart-needed` (the file can be read again and Eva still runs with other settings). For every state but `ok` it also has a `message` to show. Neither names a path or a setting.

`GET /api/local/doctor` answers the rows of `eva doctor` and a `model-<id>` row for each model Eva uses. `?fresh=1` runs the checks now and also looks for missing model keys. A row that Eva can repair has `repair`, one sentence that says what the repair does. While `/api/health` says `restart-needed`, the `settings-file` row is a warning with the command to restart Eva.

On a Mac there is a `small-browser` row. While the browser is missing it is a warning when an agent has a private browser, and `skip` when none has. Its download is no repair of this route. A `hidden-browser` row names a program that holds a copy of the person's browser without a window; `POST /api/local/doctor/repair` ends that copy only for a page on this computer and answers `403` for any other. `POST /api/local/small-browser` takes `{"action": "status"}`, `{"action": "get"}` (the person's yes to the download) or `{"action": "cancel"}` and answers `installed`, `megabytes` and `job`: `null`, `{"installing": …}` with `step`, `megabytes` and `of_megabytes`, `{"ready": true}` or `{"problem": "…"}`. On other systems the answer is `null`.

`POST /api/local/sign-in-browser` does the same for the browser with a window in which a person signs in for an agent on a Mac. It answers only a page on the computer running Eva, and `403` to any other. `installed` is also true when Google Chrome for Testing is in the Applications folder. `usual` says whether an ordinary browser can show the window without the download.

```http
POST /api/local/doctor/repair HTTP/1.1
Content-Type: application/json

{"id": "settings-file", "shown": "Keep the broken file under a new name, then put the last settings that worked (/home/user/.eva-runtime/eva.toml.last-good) back as /home/user/.eva-runtime/eva.toml.", "dry_run": false}
```

`shown` is the `repair` sentence of the row as the person saw it. When Eva would do something else by now, she changes nothing and answers `skipped`. Without `shown` she does the repair that fits now.

Response (`200 OK`):

```json
{
  "id": "settings-file",
  "title": "Settings file",
  "outcome": "repaired",
  "reason": "The check is fine now.",
  "changes": ["Keep the broken file under a new name, then put the last settings that worked (/home/user/.eva-runtime/eva.toml.last-good) back as /home/user/.eva-runtime/eva.toml."],
  "kept": ["/home/user/.eva-runtime/eva.toml.broken-20261221-101500"],
  "after": {"id": "settings-file", "title": "Settings file", "status": "ok", "detail": "/home/user/.eva-runtime/eva.toml parsed with no unknown keys.", "fix": ""}
}
```

`outcome` is `repaired`, `skipped`, `failed`, or `planned` when `dry_run` is `true`. A dry run changes nothing. An unknown `id` answers `404`. See [What Eva repairs](safety.md#what-eva-repairs).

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

Returns built-in routines and, when `[routines] custom_enabled = true`, routines made from plain words in the same `routines` array. Every row carries `"kind": "builtin"` or `"kind": "custom"` alongside all legacy fields (`id`, `title`, `enabled`, `disabled_reason`, `schedule`, `running`, `current_run`, `last_run`, `last_problem`, `next_due_at`, `can_run_now`, `activity_thread`), so older apps that ignore `kind` still render a sensible row. The separate `/api/routines/custom/*` routes remain unchanged. A routine there can have a `model` such as `lane:<id>` or `lane:<id>:<level>`: only this model answers. An empty text follows the usual order. Leave the field out of a change to keep the saved one.

### The phone chat in `/api/routines/custom/*`

`send_result` says whether the whole answer of a run that started by itself also goes to the Telegram chat of the person. Leave it out of a change to keep the saved choice. Changing it from `false` to `true` needs Eva's own page on the computer that runs her. From anywhere else the answer is `403` with "Only you, at the computer that runs Eva, can turn this on." and nothing is saved. A run has `phone` with what happened, such as "Sent to your phone chat" or "Not sent: quiet hours". It is missing when there was nothing to send. The list has `phone_chat`, which is true while a chat is connected.

### Schedules in `/api/routines/custom/*`

A `schedule` has a `kind` and, for a kind that follows the clock, a `time` and the day in `on`:

| `kind` | `on` |
|---|---|
| `daily`, `weekdays` | none |
| `weekly` | `mon,thu`, or `mon every 2 weeks from 2026-12-28`. Leave `from` out and Eva adds the first day it runs. |
| `monthly` | `1,15`, `last day`, `first mon` to `fourth mon`, `last fri`, or several of them. `29` to `31` mean the last day in a shorter month. |
| `once` | `2026-12-24` |

`time` is one time such as `09:00`, or up to 24 of the same day such as `09:00,12:00,15:00`. The other kinds are `manual`, `every_hours` with `hours`, `after_run` with `when`, `after_routine`, `page_changes` and `new_files`. A routine that follows the clock comes with `words`, such as `On the first Monday of each month at 09:00`. Older schedules keep their form.

`POST /api/routines/custom/when` takes one schedule and saves nothing. It answers with the `schedule` in the form Eva would save, its `words` and the `next` three times, or with `400`, `error` and `field`. Send the `id` of a saved routine as well when you change it, so that a schedule of every few weeks stays in its weeks.

`POST /api/routines/custom/draft` answers with the same `next`. When the sentence has a rule that no schedule keeps, `cannot` holds these words, `unsure` is true and the schedule is `manual`.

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

Lists discovered coding sessions for a folder (optional `?folder=<path>`, `?limit=<n>`, `?harness=<name>`, `?words=<words>` and `?before=<next>`). `?all=1` lists those of every folder. A path may begin with `~/`. Returns an empty `sessions` list when the folder is empty or missing, and `"folder_missing": true` when there is no such folder. `next` is the `before` of the next page, or `null`. A session without a name of its own has the start of its first message as its title. There is no other message text in the list.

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
      "session_id": "sess-alpha",
      "tool": "Claude Code",
      "harness": "Claude Code",
      "store": "account",
      "title": "Fix demo-repo build",
      "folder": "/home/user/demo-repo",
      "project": "demo-repo",
      "when": "2026-12-04T10:01:00Z",
      "date": "2026-12-04",
      "updated": "2026-12-04T10:01:00Z",
      "running": false,
      "can_continue": true,
      "command": "claude --resume sess-alpha",
      "ended": false,
      "ended_at": null,
      "turns": 2
    }
  ],
  "next": null
}
```

`running` says that its own program still has it open. `can_continue` says that Eva can go on with it in Work. A row whose folder is gone also has `"folder_missing": true`. With `all=1`, `turns` is `null`, because counting them would mean reading every file.

### `GET /api/local/sessions/{id}`

Returns session metadata and the newest turns (optional `?folder=<path>`, `?limit=<n>`, and `?before=<first>` for the turns before those). Without `folder` the session is found in every folder. Returns `404 Not Found` when there is no such session.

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
  "running": false,
  "can_continue": true,
  "project": "demo-repo",
  "total_turns": 2,
  "first": 0,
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

Returns the safe resume command and arguments for the session (optional `?folder=<path>` or JSON body `{ "folder": "<path>" }`) and clears any persisted ended state without spawning a shell. Returns `404 Not Found` if the session does not exist, and `409` with the code `still_open` while its own program has it open. `POST /api/local/work-sessions` with its id as `resume_session_id` answers the same. It answers `409` with the code `already_in_work` when a Work session that has not ended goes on with that session. The first `status` event of a new one holds `before`: the `id` in this history and the number of `turns` that were there.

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

- `GET /api/dots/{id}/threads?limit=<n>` — every chat has `project_id` (a project id or `null`) and `running`. `?archived=true` lists the archived chats instead. Newest first. `limit` defaults to 200 and is capped at 1000; `has_more: true` means older chats were left out.
- `POST /api/dots/{id}/threads` — optional `"project_id"` starts the chat in a project; `404` `no_such_project` when it does not exist.
- `PATCH /api/dots/{id}/threads/{thread_id}` — body `{"title": "…"}`, `{"project_id": "p_…"}` (`null` or `""` for no project) and/or `{"archived": true}`. Renaming does not change the chat's place in the list. Moving a chat resets the chat engine's saved working state for it so the next answer starts in the new folder; messages are kept. Errors: `404` `no_such_thread`, `404` `no_such_project`, `400` `empty_title`, `400` `bad_request`.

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

- `DELETE /api/dots/{id}/threads/{thread_id}` — hides the chat everywhere and answers `{"ok": true, "undo_seconds": 60}`. After that time its messages, files and saved model sessions are removed. `409` `chat_busy` while Eva answers in it.
- `POST /api/dots/{id}/threads/{thread_id}/restore` — brings a deleted chat back within that time.
- `POST /api/dots/{id}/threads/{thread_id}/branch` — body `{"message_id": 12}`. Makes a new chat with everything up to and including that message, its files too, and answers `{"thread": {…}}`. Permissions given in the first chat are not copied. `404` when the chat or the message is not there.
- `GET /api/references?q=<words>` — `{"chats": [{"id", "title", "agent", "project_id", "updated_at", "archived_at"}], "sessions": [the same fields]}`: at most eight chats of all agents and eight Work sessions whose title has every word, or whose ID is exactly this. Newest first.
- A message that mentions `[title](#/chat/<agent>/<thread>)`, `#/work/s/<session>`, `#/work/p/<project>` or `#/agents?id=<agent>` is saved as it was written. Eva adds the title, the ID and, for a chat or a session, a bounded quote to what the model reads.
- `GET /api/dots/{id}/chat/search?q=<words>` — `{"found": [{"thread_id", "title", "archived", "message_id", "sender", "line", "created_at"}]}`: the newest message of each chat that has every word, at most 40 chats.

### Running answers, files and new versions

- `GET /api/dots/{id}/chat/live?thread_id=<id>` — joins the answer that a chat is writing now, as the same server-sent events as the chat stream, with everything written so far first. With nothing running it sends one `idle` event.
- The chat stream starts with a `started` event that has the `message_id` of the saved question and its `turn_id`.
- `POST /api/dots/{id}/chat/files?thread_id=<id>&name=<name>` — the body is the file itself. Answers `{"file": {"id", "name", "kind", "mime", "size"}}`, where `kind` is `image`, `video`, `pdf` or `text`. A video also has `seconds` when its length is known, and a PDF has `pages` when its text could be read. `guarded` is `true` when Eva took a secret out of the text. Images up to 10 MB, videos (MP4, MOV or WebM) up to 500 MB, PDFs up to 50 MB, text up to 256 KB. A file that is never sent is removed after a day.
- `GET /api/dots/{id}/chat/files/{file}` reads a file. `DELETE` takes back one that was not sent yet. `POST` with `?thread_id=<id>` copies a sent file for a new message without sending its bytes again, and answers like an upload.
- `GET /api/dots/{id}/chat/files/{file}/preview` is one JPEG picture of a video. `404` when this computer has no tool that can make it.
- `GET /api/video` — `{"on", "watcher", "watcher_name", "models": [{"id", "name"}], "tools", "ffmpeg", "words", "notes"}`: whether agents may watch videos, who watches when the model of a chat takes none (`""` asks, `here` is this computer), the connected models that take video, and how many videos Eva keeps notes about.
- `PUT /api/video` — `{"on": true}`, `{"watcher": "<model id>"}` or both, with the header `X-Eva-Agent`. `403` when another device wants to turn it on or choose a model.
- `DELETE /api/video/notes` forgets every saved answer and transcript.
- A chat message takes `"files": ["<file id>", …]` (at most eight) and `"replace_from": <message id>`. The second removes the chat's last question and everything after it before the new message is saved. It needs the `X-Eva-Latest-Message-Id` header, and `409` `chat_changed` means that the chat has newer messages. `400` `chat_file` names a file that cannot be used, for example an image for an agent that cannot see it.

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
{ "token": "<the sign-in token>", "server_name": "studio", "version": "0.31.0" }
```

This is the only answer from Eva that contains the sign-in token. The code is used up; Eva remembers the device name, what the code was made for and the time (shown by `GET /api/local/phone/pair`) and writes `phone_paired` with the device name to its audit trail, or `browser_paired` when the code was made for a browser. The token and the code are never written there.

Errors:

- `403 Forbidden` — wrong code.
- `410 Gone` — no code is waiting, it expired, or it was already used. Five wrong codes against one waiting code cancel it, so the next try also gets `410`.
- `429 Too Many Requests` with `Retry-After` — 10 failed tries within 10 minutes from one address. The right code made with `"for": "browser"` still works then.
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
      "name": "New skill",
      "level": "guarded",
      "description": "Makes a skill folder with SKILL.md and checks it for mistakes and leaked secrets. It stays off until you approve it.",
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
      "name": "New tool server",
      "level": "guarded",
      "description": "Makes a small tool server (MCP) that runs on this computer and uses no network. It stays off until you approve it.",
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

## Menu of models

Feature flag: `model_menu`. Only the owner can use these routes. No answer contains a key or the address of a server.

### `GET /api/local/model-menu`

Answers from what Eva has saved and asks no provider. `accounts` has one entry for each account, sign-in and group of local models. `models` holds the ones that are switched on, starred or in use, and `on` and `total` count all of them.

- `?account=<id>` gives all models of one account.
- `?search=<words>` gives the models that are switched off and fit the words.

```json
{
  "accounts": [
    {
      "id": "shared:studio", "name": "Studio", "kind": "openrouter", "kind_label": "OpenRouter",
      "engine": "harness", "engine_label": "Eva Native", "state": "ready", "detail": "", "problem": "",
      "total": 340, "on": 12, "listed_at": 1766400000, "stale": false,
      "can_refresh": true, "can_add": true, "can_check": true,
      "models": [
        {
          "id": "demo/coder", "model": "demo/coder", "name": "Demo Coder", "efforts": ["low", "high"],
          "default_effort": "low", "effort": "high", "context": 128000, "tools": true, "images": false,
          "price": { "input": 0.08, "output": 0.1 }, "free": false, "favourite": true, "on": true, "custom": false,
          "engines": ["harness", "omp", "pi"],
          "route": {
            "engine": "harness", "profile": "shared:studio", "model": "",
            "work": { "harness": "eva", "preset": "lane:studio", "model_connection": "", "model": "" }
          }
        }
      ]
    }
  ],
  "current": { "chat": { "account": "shared:studio", "model": "demo/coder", "effort": "high" }, "work": null },
  "next": {
    "can": true, "on": true, "undecided": false, "work": false, "first": "shared:studio", "changed": true,
    "models": [
      {
        "id": "local-gpu", "account": "local", "row": "local-gpu", "effort": "", "name": "Demo 9B", "model": "demo-9b",
        "label": "Local model", "detail": "Local model", "added": false, "on": true, "off_in_file": false, "ready": true, "problem": null
      }
    ]
  }
}
```

- `state` is `ready`, `sign_in`, `not_checked`, `checking` or `off`. An account is `off` when the owner turned off all its models of the settings file; `turned_off` lists them.
- `problem` says why the account did not answer the last time, at `checked_at` (seconds since 1970). `fix` is what repairs it: `key`, `sign_in` or `account`.
- `stale` is `true` when the list is older than a day.
- `effort` is the level the person chose last for this model, and `default_effort` what it gets without a choice.
- `route` says how to use the model. In a chat, send `engine` as the engine, `profile` as the account and `model` as `chat_model`. For a session, send `work`, with `model` as `agent_model`. Add a level as `model:level`, or as `thinking:level` when `model` is empty. For OMP, the level goes behind `preset`.
- `route` is `null` for a model of an API account that nobody has used yet. Send `choose` first.
- `next` says what takes over when `current.chat` does not answer. `can` is `false` when that program answers by itself. `on` says whether the next one takes over, and `work` whether that also holds for new sessions. `undecided` is `true` when nobody chose yet whether another provider may answer for the account in `current.chat`; send `next` with `on` to decide. `models` are the others in their order, without the default. `account` and `row` find one of them in `accounts`, and `added` marks a model of an account that takes over in Chat only.
- `own` is there when Eva Native uses the sign-in of a vendor’s program itself. It is the route of the same model in that program.

### `POST /api/local/model-menu`

The body names one `action`.

| `action` | Fields | What it does |
| --- | --- | --- |
| `refresh` | optional `account`, `stale` | Asks the providers for their lists and answers like `GET`. With `stale` it asks only for lists older than a day. |
| `show` | `account`, `models`, `on` | Switches models on or off in the menu. An empty list means the whole account. |
| `favourite` | `account`, `model`, `on` | Sets or removes the star. |
| `level` | `account`, `model`, `effort` | Remembers a level for the next time. |
| `add`, `forget` | `account`, `model` | Adds a model by its ID, or removes one that was added. |
| `check` | `account`, `model` | Sends one small request to the model. The answer has `works` and, when it did not work, `problem`. |
| `choose` | `account`, `model`, optional `effort` | Makes the model ready to use and answers its `route`. |
| `default` | `place` (`chat` or `work`), `account`, `model`, optional `effort` | Starts new chats or new sessions with this model. For chats, the default before stays as the first that takes over. |
| `clear_work` | none | Lets Eva decide again what new sessions start with. |
| `next` | `order`, `off`, `on`, at least one | Changes what takes over: the IDs of `next.models` in their new order, all IDs that are turned off, and whether the next one takes over at all. The default stays what it is. |
| `add_next` | `account`, `model` | Lets one more model of an account take over, behind the others. |
| `reset_next` | none | Goes back to the order of the settings file. |

### `POST /api/local/work-sessions/{id}/choice`

Changes the model or the level of a session of Eva Native, Codex or Claude Code from its next message on. Send `harness`, `preset`, `model_connection` and `agent_model`. `GET /api/local/presets` has `session_choice: true` when this works. A change of the agent or the account, an ended session or a level that the model does not take returns `409` with the code `model_unavailable`.

For a new session, `GET /api/local/presets` has `work_default` when the owner chose a default for Work: `harness`, `preset`, `model_connection` and `agent_model`, ready to send. A project’s `last_profile` describes its last saved settings, not a session started with `session_only: true`. A start that names none of these uses the project’s settings, then the default. The default ends when its account is removed, and when a newer default is saved for its program or for every new session.

---

## Model order

The order of the models Eva uses for chat, and which of them are switched on, while she runs. The file (`[[lanes]]` in `<EVA_HOME>/eva.toml`, or the older `[models]` tiers) is the base; the owner's choice is stored by the daemon (setting `models.order`) and laid over it. A change counts from the next chat turn and routine, without a restart; a turn that is already running keeps the models it started with. `GET /api/overview` (`models`) and `GET /api/local/lanes` follow the new order, and a model the owner switched off shows `enabled: false` there.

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
  "chats": { "start": "order", "id": "backup", "takes_over": true },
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
- `chats`: what new chats start with. `start` is `"order"` (a model of the settings file), `"account"` (a model of a saved account) or `"program"` (a program that answers by itself, such as Codex). `id` names it, `name` is its name on the Models page, and `label` is there for the last two. `takes_over` says whether the next model answers when this one does not.
- `lanes`: in the order Eva tries them now. `name` is the name on the Models page, `label` the one in the settings file. A model of an account that was added to take over in Chat has `"added": true`; routines and notes do not use it. `kind` is `"vertex"`, `"openai"` or `"cli"`; `host` is set for `"openai"` models only. `on` is `false` when the model is switched off, and `off_by` says by whom (`"owner"` or `"config"`). `ready` is `false` when the model's key could not be found at start. An empty `purposes` list in the file is shown as all three.
- `config_order`: the order in the file.
- `notes`: plain sentences worth showing; may be empty.

### `PUT /api/models/order`

A JSON object with at least one of these keys:

- `"order": ["id", ...]`: these models come first, in this order; the others keep the file's order after them. Replaces the stored order.
- `"off": ["id", ...]`: the complete set of models the owner switched off. Replaces the stored set; `[]` switches them all back on. A model that is off in the file stays off whatever is sent.
- `"first": "id"`: use this model now: it moves to the front, is taken out of the owner's off set and becomes the default for chats. Applied after `order` and `off` when sent together.
- `"takes_over": true | false`: whether the next model answers when the default does not. Without a choice it does for a model of the settings file, and does not for a model of an account.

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
| `409` | `work_default` | `off` names the model that new Work sessions start with (`lane` names it). |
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

The check is made inside the launch itself, so it holds for every way of starting a run: `POST /api/wb/launch`, `POST /api/wb/swarm`, a run asked for in chat, and `/wb` on the message bot.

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

Returns the active `chat_engine` (`harness`, `freehand`, `omp`, `pi`, `claude`, `codex`, `agy`, `classic`, or one of the [other coding agents](more-coding-agents.md)), `chat_mode` (`chat`, `freeform`, `plan`, or `build`), detected `available_agents` (with `available`, `ready`, `supports_chat`, `supports_runs`, `supports_plan`, `login_preset`, and `wb_profile` — without ever reading vendor tokens), `wb_options` (`workflows` and `profiles` for the Chat quick-run launcher), `freehand` capability/Vertex ADC readiness status, and reachable `local_lanes`.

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

- `GET /api/local/terminal/presets` — lists the built-in choices, including the shell, sign-in commands and diagnostics. A program can appear here even if it is not installed.
- `GET /api/local/terminal/sessions` — lists active terminal sessions.
- `POST /api/local/terminal/sessions` — creates a PTY session (`{ "preset": "shell", "cwd": null, "cols": 120, "rows": 32 }`) and returns `{ "session": { ... }, "ws_url": "/ws/terminal/<id>", "ticket": "<single-use>", "ticket_ttl_secs": 15 }`.
  If Eva cannot start the program for a preset, the response is HTTP 404 with `code` set to `program_not_found`. The message names the program and omits the command line and local paths. A shell or PTY startup failure returns HTTP 500 with `code` set to `spawn_failed`.
- `DELETE /api/local/terminal/sessions/{id}` — terminates a session.
- `GET /ws/terminal/{id}` — WebSocket upgrade enforcing `Origin` == `Host` (anti-CSWSH) and Cloudflare Access (when configured). The client must send `{ "type": "auth", "ticket": "<ticket>" }` as the first text frame within 5 seconds; tickets are single-use with a 15-second TTL. Lifecycle events write `terminal_opened`, `terminal_attached`, `terminal_closed`, `terminal_expired`, and `terminal_rejected` to the audit log.

---

## Eva MCP server

Feature flag: `mcp_server`.

### `POST /api/local/mcp`

Authenticated Streamable HTTP Model Context Protocol (JSON-RPC 2.0) endpoint exposing Eva planning, workspace, question, checklist, web, memory, run, skill, artifact, and federated plugin tools: `eva_work_plan`, `eva_ask_user`, `eva_todo_update`, `eva_projects_list`, `eva_runs_list`, `eva_runs_start`, `eva_memory_search`, `eva_memory_remember`, `eva_memory_scope_list`, `eva_memory_scope_bind`, `eva_memory_record`, `eva_memory_rate`, `eva_spaces_save`, `eva_web_read`, `eva_web_search`, `eva_skills_list`, `eva_skills_read`, `eva_send_file`, `eva_plugins_list`, `eva_plugin_load`, and `eva_plugin_call`. Oversized tool outputs are automatically materialized cleanly.

A connected app is listed only when all agents may use it, and My Chrome never is. A call to a tool of an app that changes something is refused until that tool is allowed for the app, because nobody can be asked here.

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

Check `plugin_crud` for account management and `plugin_project_access` for project
access. [What an app may do](plugins.md#what-an-app-may-do) explains the three groups.

- `POST /api/local/plugins/accounts` — add a named account for a catalogue service (stores secrets in the OS vault or owner-only `plugin-secrets.json` fallback, never returning secret values).
- `PUT /api/local/plugins/accounts/{account}` — update non-secret fields, harness enablement, or credentials on a saved account.
- `DELETE /api/local/plugins/accounts/{account}` — remove a saved account and delete its stored secrets.
- `POST /api/local/plugins/{account}/install` — an explicit local adapter download for one catalogue service. Send `{"service":"playwright","repair":false}` to install, or `repair:true` to replace an installed version. Connections and grants are unchanged. During new account creation send `install_adapter:true` only on an explicit install action when the service advertises `setup.installable`. The client must refresh the catalogue after success.
- `POST /api/local/plugins/accounts/{account}/test` — check account settings, stored credentials, and local launcher readiness.
- `GET /api/local/plugins/{account}/tools` — what the app may do, from the last known list. It starts no program and contacts nobody. It returns `listed` (when the app last gave its tools, or empty), `on`, `looks_only`, `groups` and `programs`. Each group has `id` (`reads`, `changes` or `danger`), `label`, `rule` (`allow`, `ask` or `off`), `different`, `fresh` and `tools`. Each tool has `name`, `title`, `summary`, `rule`, `own` (its own choice or `null`), `follows` (what its row means for it), `note`, `fresh` (`new`, `changed` or empty) and `print`.
- `POST /api/local/plugins/{account}/access` — change that. Send any of `groups`, such as `{"changes":"ask"}`, `tools`, such as `{"create_issue":"allow"}` with `null` for a tool that follows its row again, and `seen`, such as `{"create_issue":"<print>"}` for a new or changed tool that the person has looked at. A `print` from an older version does not count. It returns the same as `GET …/tools`.
- `POST /api/local/plugins/{account}/program` — let the chats of another program use the tools that run without a question. Send `{"program":"codex","on":true}`; the programs are `claude`, `codex`, `omp` and `pi`. It returns the same as `GET …/tools`.
- `POST /api/local/plugins/{account}/project` — grant or revoke access for one saved project. Send `{"project_id":"p_example","enabled":true}`. Other projects retain their settings.

### Connect a server in one step

Check `plugin_connect`. These routes need the owner. No answer holds the value of a key.

- `POST /api/local/plugins/understand` with `{"text":"npx -y demo-server"}` reads an address, a command, JSON, TOML or a name. It returns `servers`, each with `label`, `transport`, `runs` (what will be contacted or started), `fields` (`slot`, `label`, `secret`, `required`, and `given` when the text held a value), `missing_program`, `own_form` and `accounts`, the connected accounts of this app with the `agents` that use them. Send `keys` (slot to placeholder) from a notice, and `held` lists the slots whose key Eva still has; `lost` is `true` when a restart took one. For an app of the catalogue that takes a sign-in with the browser, `sign_in` holds its `address`, and `sign-in` below works without a try to `connect` first. Nothing starts and nothing is saved.
- `GET /api/local/plugins/found` returns the same for servers in the settings of other programs, with `found` (an id), `name` and `programs`.
- `POST /api/local/plugins/connect` with `text` and `pick` (a position in `servers`), or with `found`, plus `label`, `fields`, `secrets` and `keys` by slot, saves the server, contacts or starts it and lists its tools. It returns `ok`, `new`, `account`, `label`, `app` (the same as `GET …/tools`) and `agents` with `can_use`. A new app is on for every agent whose settings allow apps. When the server does not answer it returns `ok: false` with `problem`, and nothing is saved. `asks_sign_in` is `true` when the server wants a key; send the request again with `with_key: true` and the secret `access_key`. With `account`, a new key goes to that connected account. `sign_in_at` names the site when the server offers a sign-in with the browser.
- `POST /api/local/plugins/sign-in` with the same body, or with `{"account":"…"}` for an app whose sign-in ended, prepares a sign-in. It returns `id`, `site` and `open`, the page to show as a link. `GET /api/local/plugins/sign-in/{id}` returns `waiting`, and `result` with the answer of `connect` when the person is done. `DELETE` stops it. Eva waits ten minutes, for one sign-in at a time, on a port that only its own computer reaches.
- `POST /api/local/plugins/{account}/who` with `who` as `"everyone"`, `{"agents":["scout"]}` or `{"chat":{"agent":"eva","thread":"…"}}` changes who may use the app. `GET` returns the present choice.
- `POST /api/local/plugins/{account}/give` with `{"agent":"scout"}` adds one agent and changes nothing for the others.
- `POST /api/local/plugins/{account}/check` asks the server for its tools again. It returns `ok` and `app`, or `problem` with `sign_in_again` when a sign-in with the browser ended and `refused_key` when the app refused the key. `POST /api/local/plugins/{account}/switch` with `{"on":false}` turns the account off for everyone and keeps its choices.

### Cards under an answer

A tool of Eva Native can put a card under its answer. It is a notice with a `kind`, one sentence in `text` and, for some kinds, `data`. In Chat it stands in the `notices` of the message. In a Work session it is a `card` event after the answer. A client that does not know the kind shows the text.

- `connect_app`: `connect` is the text to send to `understand`, with `<your-key>` where a key stood. `data.keys` names the fields whose key came with the person's message, as placeholders. The value is never in a notice.
- `find_skill`: `data` has `query`, `items` as `find` of `/api/market` returns them, `problems` and, in a project, `project` with `id` and `name`. Without `items` nobody has searched yet: offer `find` with this `query`.
- `key_refused`: an app refused its key. There is only the text.
- `next_steps`, in Chat only: `data.steps` holds up to three messages that the person could send next. The text is empty.

### Work in a folder from a chat

Feature flag: `open_folder`. A chat message can carry a notice of the kind `open_folder:<id>`. The card behind it belongs to the owner.

- `GET /api/open-folder/{id}` returns `state` (`open`, `starting`, `started` or `dismissed`), `folder`, `name`, `exists`, `holds` (such as `1 video, 35 MB`), `task`, `model` (`account`, `model`, `effort`, and `name` and `level` to show), `access`, `full_access` (the person asked for it), `everything` (the answer of `GET /api/asking-off/offer`), `files` (how many files of the chat go along), `note` and `session`. A session has `id`, `state` (`working`, `ready`, `needs_you`, `finished`, `problem`, `stopped` or `gone`) and `text`, the first lines of the result.
- `POST /api/open-folder/{id}` with `{"op":"start","task":"…","everything":false}`, and `model` with `account`, `model` and `effort` when the person chose another one, creates a missing folder, adds the project and starts the session. It works on the computer that runs Eva only, as [asking off](#allowing-everything-for-one-chat-or-work-session) does. `{"op":"dismiss"}` closes the card.

Both answer with the card. Refusals have the code `owner_only`, `not_here` or `cannot_stop_asking` (403), `card_gone` (404), `no_task` (400), `not_started` (409, with the reason) or `folder_changed` (409: read the card again and let the person look at it). The first result of the session comes into the chat as a message with a notice of the kind `folder_result`.

---

## Session-scoped tool approvals

Feature flag: `session_tool_allows`.

Pending `harness_tool` approval cards can include `session_allow_key` and `session_allow_label` inside `action_payload_json`. A reversible file change in a verified folder or a supported app launch uses the placeholder `scoped`. Show the label to the person. The daemon checks the original pending step and its folder or app again before it remembers a decision. A general command, a file transfer or an irreversible step has no such offer.

### Approving for the rest of a chat

Pass `"allow_session": true` (or `"scope": "session"`) on `POST /api/approvals/{id}/decide` with `"decision": "approve"`:

```http
POST /api/approvals/<id>/decide HTTP/1.1
Authorization: Bearer <token>
Content-Type: application/json

{ "decision": "approve", "allow_session": true }
```

Saves `(dot_id, thread_id, allow_key)` in SQLite (`chat_session_allows`), writes audit line `approval_session_allowed`, defaults `decision_note` to `"Allowed for this chat"`, and includes `"session_allowed": true`, `"session_allow_key"`, and `"session_allow_label"` in the response. Later turns in the same thread run matching calls without prompting; other threads still ask. Never bypasses unattended routines or read-only backup lanes.

### The question of an app

When the step belongs to a connected app, `action_payload_json` also has `app`: `name`, `title`, `tool`, `values` (pairs of a name and a value), `more` (how many values are not among them), `arguments` (the exact call) and `always`. Pass `"scope": "always"` with `"decision": "approve"` to set this tool to **Allow** on the page of the app. It is accepted only when `always` is not empty, so never for a tool that deletes, sends or pays. A pending request of a Work session has the same `app`, and its `decision` can be `always`.

### `GET /api/dots/{dot_id}/session-allows?thread_id=<tid>`

Lists the chat’s saved choices. Each entry in `allows` has an `allow_key`, a `label` and a `created_at` time. Show the label and pass the returned key unchanged when revoking that choice. A pending card’s `scoped` placeholder cannot revoke a saved choice.

### `DELETE /api/dots/{dot_id}/session-allows?thread_id=<tid>[&allow_key=<key>]`

Revokes one specific allowance (when `allow_key` is given) or clears all session allowances for that chat thread.

### Allowing everything for one chat or Work session

Feature flag: `asking_off`. Name one chat with `dot_id` and `thread_id`, or one Work session with `session_id`. `computer=<name>` names work on a saved computer, and `other_evas=true` the work of your other Evas on this one; see [Working freely on another computer](safety.md#working-freely-on-another-computer). A name that is not saved answers `404` with the code `no_computer`, and `403` with `cannot_stop_asking` means that it cannot be turned on now, with the reason.

- `GET /api/asking-off?dot_id=eva&thread_id=<tid>` or `?session_id=<id>` — what is on now.
- `POST /api/asking-off` with the same names and `"understood": true` — stop asking, and answer the requests that wait. It needs the owner’s signed-in session on the computer that runs Eva: a loopback address, the same origin and the header `X-Eva-Agent: active`.
- `DELETE /api/asking-off?…` — ask again. Any signed-in window of the owner may do this.
- `GET /api/asking-off/offer` — before a session exists: `offered`, `reason`, `warning`, `still_asked` and `hours`. To start a Work session this way, add `"allow_everything": true` to `POST /api/local/work-sessions` with the same header. It works for Eva Native with project tools and for OMP. A refusal has the code `cannot_stop_asking` and starts nothing.

```json
{ "asking_off": true, "since": "2026-01-10T09:00:00Z", "until": "2026-01-10T17:00:00Z", "hours": 8,
  "offered": false, "reason": null, "allowed_count": 1,
  "allowed": [{ "tool": "run_command", "what": "cargo test", "at": "2026-01-10T09:01:00Z" }],
  "warning": "Until this session ends, …", "still_asked": "Eva still asks before …" }
```

`offered` says whether this window may turn it on, and `reason` why not. With `computer=<name>`, `note` says that this computer did not hear yet that you turned it off. Refusals have the code `not_the_owner_here` (403), `confirm_first` (400, `understood` is missing), `above_work_level` or `cannot_stop_asking` (409). The state lives in memory, so a restart ends it. `allowed` holds the newest 200 of at most 500 saved steps and stays after asking is on again. See [Safety](safety.md#allowing-everything-for-one-session) for what is still asked.

A `harness_tool` card carries `covered` (whether this answers it), `why`, and `command` with `folder`, `change` or `address` when they apply.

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
- `GET /api/local/work-sessions?activity=true` — refresh only `sessions`, `needs_you`, `progress`, `left`, `checked_at` and `has_more`. This skips project, sandbox and Git inspection. Use the full list when you need updated project settings or branch status.
- A chat of `eva` in a folder is a session of the harness `eva` with `kept_by: "terminal"`, as long as only a terminal wrote into it. `open_in_terminal: true` means that a terminal has it open: `input`, `resume` and `DELETE` then answer `409 open_in_terminal`. In a folder that is no project, `input` and `resume` answer `409 no_project`. Both fields are missing for other sessions. No event is sent when a terminal writes; read the session again.
- `GET /api/local/work-sessions/{id}` — returns session metadata, persisted events, pending approvals/questions, queued messages, live todos and `goal`.
  `goal` is the last Persistent goal of the session or `null`: `text`, `state` (`running`, `paused`, `ended` or `stopped`), `until`, `money` (the limit in US dollars or `null`), `spent`, `note` (why it waits), `again` (the next try) and `report` at the end.
- `POST /api/local/work-sessions/{id}/goal` — change a Persistent goal: `action` is `pause`, `go_on`, `off` or `limits`, and `limits` takes `hours` (from now, up to 72) and `money` (up to 1000, `0` for no limit). Answers `{"goal"}`. `400` has the code `invalid_limit` or `price_unknown`, and `409` `no_goal`.
- To start a goal, add `"persistent": {"hours", "money"}` to a new session with a `prompt`, or to `…/input`. Both limits are optional. `400` `persistent_unavailable` when the session is not Eva Native with project tools.
- `GET /api/local/work-sessions/{id}/events?after=<seq>` — Bearer-authenticated SSE stream replaying persisted events after `seq` and streaming live updates (`text_delta`, `thinking_delta`, `tool_start`, `tool_update`, `tool_end`, `todo_update`, `queue_update`, `question`, `approval_request`, `proof`, `status`, `card`, `turn_end`, `error`). A `card` holds a [notice](#cards-under-an-answer).
  A `status` with the `state` `goal` carries the changed `goal`, `next_steps` carries up to three `steps` before a `turn_end`, and `going_on` says in `text` why Eva goes on without a message.
- `GET /api/local/work-sessions/{id}/gauges` — the numbers of the conversation, with the fields of the [`gauges` event](stream-contract.md#events) of a chat. An Eva that does not know it answers 404. 
- In a session of Eva Native, `tool_start` has the `kind` of the step, and `tool_end` has `kind`, `state`, `label`, `note` and `ms`, and for a changed file `path`, `added` and `removed`, all as in the [`step` event](stream-contract.md#nested-shapes) of a chat. Its answer comes in `text_delta` events with a `message_id`, a few times a second. The end of the text waits until it cannot be the beginning of a value that Eva hides. When the answer starts again, a `status` with the `state` `retrying` and `"again": true` says so, with `why`, `try` and `of` when they are known, and the text goes on under another `message_id`.
- `GET /api/local/work-sessions/{id}/steps/{step}` and `GET /api/dots/{id}/threads/{thread_id}/steps/{step}` — one step of Eva Native or of a chat, whole. `step` is the `tool_call_id` or the `id` of its event. Answers `{"input", "output", "rows", "more", "cut"}`: the command or file, what the step printed, the changed lines as `{"sign", "line", "text"}` with the sign `+`, `-` or a blank, and how many changed lines and lines of the output are missing. Values that Eva hides are left out. Only for the owner. `404` when nothing but the line of the step was kept.
- `GET /api/local/work-sessions/{id}/gauges` — the numbers of the conversation, with the fields of the [`gauges` event](stream-contract.md#events) of a chat. An Eva that does not know it answers 404. When a step of Eva Native changed a file, its `tool_end` event has `path`, `added` and `removed` (lines).
- `GET /api/local/work-sessions/{id}/change` — the last change of files by Eva Native: `{"change": {"id", "answer", "undone", "files", "more_files", "total", "back", "partly", "left", "added", "removed", "tests", "missed", "working"}, "busy": bool}`, or `{"change": null, "busy": bool}`. `busy` is true while a turn runs or an undo or redo is under way, and `working` is true while the turn that made this change is still running. `total` counts every changed file, also beyond those listed; after an undo `back`, `partly` and `left` count files wholly back, partly back and left as they are (all 0 when not undone). `missed` holds whole sentences about command changes Eva did not keep. Each of the `files` has `path`, `added` and `removed`, and `new_file`, `deleted`, `unsure`, `partly`, `note` and `stays` (why an undo or redo left it as it is) when they apply. `?lines=true` adds `rows`, each `{"sign", "line", "text"}`, and `more`, how many are missing. `tests` has `passed`, `line` (the command) and `why` (the reason when it is not checked). Only a test command that Eva saw end well after the last change counts. `answer` is the `turn_id` of the message in a chat, and in a session the `seq` of the newest event when the turn began. `undone: true` means that the change was taken back and can come again. It also answers while a turn runs.
- `POST /api/local/work-sessions/{id}/undo` — takes back what Eva Native changed in files with the last message that changed any. `{"look": true}` only says what would happen, `{"redo": true}` takes the last undo back, and `also` lists paths of `unsure` files that should go back too (default empty; otherwise they stay). With `"change": "<id>"` it only touches this change: `409` `other_change` when a newer one took its place, and `"already": true` when it was taken back (or brought back) before, so that a second press never goes further. The answer has `files`, each with `path`, `added`, `removed`, `new_file`, `partly` (only its newest part goes back), `unsure` (changed while a command ran), `deleted_by_command` and `stays` (why it stays as it is), the last five only when they apply, `commands` and `later_commands`, which are not undone, and `change`, the state after it. `409` `busy` while a turn runs. An open stream gets a `status` with the `state` `files`, `change` and `undone`.
- `GET /api/local/work-sessions/search?q=<words>` — up to 40 sessions whose messages or name hold every word, the newest first: `{"found": [{"id", "title", "line", "project_name", "cwd", "status", "kept_by", "open_in_terminal", "created_at"}]}`.
- `GET /api/local/work-sessions/{id}/context` — `parts`, what fills the conversation, and `gauges`.
- `POST /api/local/work-sessions/{id}/aside` with `{"question": "…"}` — asks the model beside the work, without tools. `answer` is not kept in the session.
- `GET /api/local/work-sessions/{id}/diff` — what changed in the folder since its last commit, whoever changed it: `diff`, `cut` (it was longer) and `new`, the files Git does not know yet.
- Chats of Eva Native have the same under `/api/dots/{id}/threads/{thread_id}/`: `change`, `undo`, `context` and `aside`, and `POST …/shorten`, which makes the conversation shorter and answers `before` and `after` in tokens. `main` is the chat without an id. `aside` and `shorten` take `chat_model`, as a message does. `409` has the code `busy` while Eva answers, or `not_now` with the reason in `error`.
- `POST /api/local/work-sessions/{id}/input` — submits `send`, `queue`, or `steer` input, or `next_step` for a pressed next step, with optional idempotent `submission_id`. `files` takes up to eight IDs of files that were uploaded to this session and not sent yet. The message may be empty when there are files.
- `GET /api/local/work-sessions/{id}/files` — `{"files", "pictures", "note"}`: whether the session takes any file, whether it takes pictures, and one sentence about what does not work.
- `POST /api/local/work-sessions/{id}/files?name=<name>` — the body is the file itself. Answers like an upload to a chat, and `kind` can also be `file`. Text up to 20 MB, other files up to 100 MB, the rest as in a chat. `400` `no_files` when the session takes none.
- `GET /api/local/work-sessions/{id}/files/{file}` reads a file, `…/preview` is one JPEG picture of a video, and `DELETE` takes back a file that was not sent yet.
- `DELETE /api/local/work-sessions/{id}/queue/{item}` or `POST …/queue/{item}/remove` — removes a waiting message by its `id` (a number is its place in the list).
- `POST /api/local/work-sessions/{id}/queue/{item}/send` — sends a message that is on hold after a Stop or a restart, and resumes a session that stopped. Such a message has `held: true` in `queue`. The next `send` also sends the held messages first.
- `POST /api/local/work-sessions/{id}/interrupt` — stops the active turn without ending the session, and holds the messages that wait. The `interrupt_requested` status has `running: false` when there was no turn to stop.
- `POST /api/local/work-sessions/{id}/rename` with `title` — names a session.
- `POST /api/local/work-sessions/{id}/archive` with `archived` — takes a closed session out of the list, or puts it back. `GET /api/local/work-sessions?archived=true` lists them.
- `POST /api/local/work-sessions/{id}/delete` — deletes a closed session and its events from Eva. A `409` has the code `session_open`, `work_copy_left`, or `open_in_terminal` while a terminal has the conversation open.
- `GET` and `POST /api/local/work-sessions/{id}/access` — the access of a session that runs. `POST` takes `trust_mode`. The answer has `trust_mode`, `access` (its label), `options` (each with `allowed`, and a `reason` when it is not) and `counts` (from when a change counts). A mode above the computer’s level is refused. An `access_changed` status follows a change.
- `POST /api/local/work-sessions/{id}/answer` — answer a pending question with its `request_id` and the response for that dialog, such as `answer` for text input.
- `POST /api/local/work-sessions/{id}/decide` — send the approval's `request_id` and a `decision` of `allow`, `allow_session`, `always` or `deny`. `always` counts only for [a tool of an app](#the-question-of-an-app). Offer `allow_session` only when the pending request supplies a `session_allow_key`. Eva answers OMP once and rechecks every subsequent call.
- `POST /api/local/work-sessions/{id}/resume` — starts a stopped session again with its conversation. A `409 omp_model_missing` (also in the session's `last_error_code`) means OMP no longer lists its model. Send `{"omp_primary":{"selector":"provider/model"}}` to continue with another one.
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

### Eva's own ChatGPT sign-in

The [sign-in that OpenAI offers to open-source apps](agent-sign-ins.md#sign-in-with-chatgpt-in-eva-herself). The owner check applies to each request, responses use `Cache-Control: no-store`, and no answer holds a token. IDs of accounts begin with `cg_`.

- `GET /api/local/chatgpt`: `accounts` (`id`, `label`, `signed_in`, `uses_plan`, `ready`), and the words OpenAI asks for: `button`, `using` and `manage`, the page where a person limits the use.
- `POST /api/local/chatgpt/sign-in` with `{}` for a new account, or `{"account": "cg_…"}` for one that signs in again; `"turn_on": true` asks again for the use of the plan. Answers with `id`, `open` (the page for the browser), `port`, `minutes`, and `elsewhere`: what to do when the page is not on Eva's computer, otherwise `null`. A new sign-in ends one that still waits.
- `GET /api/local/chatgpt/sign-in/{id}`: `waiting`, and then `result` with `ok` and `account`, or `problem`. `welcome` is a sentence to show once, after the first sign-in of an account.
- `DELETE /api/local/chatgpt/sign-in/{id}` stops it.
- `GET /api/local/chatgpt/models?account=cg_…`: the `models` of the plan with `id`, `label`, `efforts`, `default_effort`, `context`, `images` and `lane`, the name with which Chat and Work use it. `again=true` asks OpenAI now.
- `POST /api/local/chatgpt/sign-out` with `account`, and `"remove": true` to forget the account too. Answers with `says`.

### The list of ways to sign in

- `GET /api/local/sign-ins`: `sign_ins`, the list of `/login`, what is ready first. Each row has `id`, `name`, `about`, `words` for the search, `rare`, `kind` (`chatgpt`, `program`, `openrouter`, `key`, `any_key`, `address`, `google`, `local` or `no`), `ready`, `state`, `note` (a condition to show before a key is asked), and `proof` with `read_on`, the page of the provider and the day on which it was read. A `no` row says `why`. The `chatgpt` row has `own` (Eva's own sign-ins) and `accounts` (those of Codex). A program that signs in by itself has `acp`, `installed`, `install`, `install_page` and `login`, and `inside`, the command to type in it. Eva does not claim that such a program is signed in.
- `POST /api/local/sign-ins/check` with `id` and `key` asks the service once and keeps nothing. `id` is `key` when nobody knows whose key it is; the answer can then be `whose`. For any other service send `{"id": "address", "address": "…", "key": ""}` first: the answer is `needs_key` with the full `address`, or the `models`.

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
| `host` | `agent` (codex, claude, agy, pi or an `id` of the [other coding agents](#other-coding-agents)), optional boolean `recheck` | `sign_in`, `checked_at` and `models` for the agent’s default route. |
| `models` | Codex, Claude Code or checked Pi profile `id` | `models` with the model IDs and `choices` with each model’s `id`, `label`, `efforts` and `default_effort`. |
| `set_model` | Profile `id` and exact `model` from that list | Updated `profile`. Only Codex accepts an empty string to restore its default. |
| `prefer` | Profile `id` and boolean `enabled` | Updated `profile`. A Pi profile requires a selected model before it can become a default. |

For a Work session send the exact profile ID as `model_connection` with its matching harness and the default preset. Pi profiles support Chat only. See [agent requirements](agent-sign-ins.md).

**Pi device sign-in** requires the `pi_chat_signin` capability and Pi 1.10.0 on macOS or Linux. Create a profile with `agent` set to `pi` and a display label. Omit `existing` and `profile`. Offer device sign-in only when `can_sign_in` is true. Pi uses its own [ChatGPT plan sign-in](https://docs.pi.dev/latest/subscriptions#chatgpt-plan) in a private folder. The owner has up to ten minutes to complete the device step. A status check alone cannot activate a new or cancelled profile.

Pi verifies the profile, not the signed-in person. The `openai-codex` provider must report a ready OAuth sign-in. A verified profile has `ready` set to true and `chat_allowed` stays false until the owner selects a model. Choose a new profile to change accounts. Each turn checks the sign-in and the exact model again. Use the profile ID explicitly with `chat_engine` and `route.agent` both set to `pi`. Pi rejects `default`. The named profile runs without shell, file tools or plugins. Eva sends the reply after Pi confirms the selected provider and model. A failed request stops without trying another account.

For Chat use `POST /api/dots/{id}/chat/routed` or the streaming variant `/chat/routed/stream`. Provide `X-Eva-Latest-Message-Id` with the last saved message ID for this thread (0 if empty). Include the usual `message`, `thread_id` and `chat_engine` fields and a `route` object. Set `route.agent` to the same engine, `route.profile_id` to the exact profile ID or `default`, and `route.confirm_history` to a boolean. Only set it to true after the user has reviewed a change of destination.

A stale conversation, missing confirmation or oversized transfer stops before saving the question. Preserve the draft for `chat_changed` or `chat_route`, including an error event on a stream. Refresh the conversation and ask the user to review it again. When only the revision of the agent moved, and the latest message, project, model, access and tools are what the user saw, Eva's own page sends the message once more with the new revision. A routed client must never retry through the legacy endpoint. The server rejects unqualified messages on a thread whose last question selected a named account.

**Default sign-ins:** `agent_sign_in` in `GET /api/local/model-connections` gives each agent’s last known `sign_in`: `missing`, `not_checked`, `signed_in`, `signed_out` or `unclear`. Reading it never starts the agent. Send the `host` action only when the owner picks the agent or asks for a check.

For Codex, Claude Code and Antigravity, `chat_model` takes `model`, `model:effort` or `thinking:effort`. For Eva Native with a saved account, `thinking:effort` changes the effort of this message if Eva knows that the service takes it. A model on your own server gets the nearest level its server takes, and `thinking:default` asks for the model’s own. Set `check_sign_in` to true to check the default route before saving the message. A signed-out agent returns `409` with the code `sign_in_required`, `agent` and `account`, and nothing is saved. The same code in a stream’s error event means the question was saved but the agent could not answer.

A Work session accepts the same value as `agent_model` when `launch_access.agent_model` is true. For Eva Native only `thinking:effort` works there, together with a `lane:` preset. The presets of `GET /api/local/presets` list the levels in `thinking_levels`.

### Other coding agents

`GET /api/local/coding-agents` lists GitHub Copilot, Grok Build, Cursor, Kimi Code, Qwen Code, OpenCode, Goose and Gemini CLI. It needs the owner and starts none of them. Each entry of `agents` has:

- `id`: the name for `harness` of a Work session, for `chat_engine` and for a chat message.
- `label`, and `program`, the file that Eva looks for. `installed` and `version`.
- `sign_in`: `missing` when it is not installed, `not_checked`, `signed_in` when it opened a conversation, `signed_out`, or `unclear`. `said` is what the agent answered then, and `checked_at` when.
- `models`: the ones it named, each with `id` and `label`.
- `install` (`page`, `unix`, `windows`), `login` and `logout`: the vendor's own commands, to show. Eva does not run them.
- `accounts`: whose account may answer, in a sentence. `plans` is false when it has no way of working that only reads.
- `tried_with_an_account`: false until it answered a whole message with somebody's account.

To check one, send the action `host` with its `id` as `agent` and `recheck: true` to `POST /api/local/agent-profiles`. Eva then starts it in an empty folder, opens a conversation and ends it. No message is sent. `agent_model` of a Work session and the model of a chat message take an `id` from `models` as it stands.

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

An invalid model or effort returns `400`. The code `effort_unavailable` means the service does not take that effort. The `routes` of `GET /api/local/model-router` list what each account takes in `effort_choices`. For your own server that is what the server said, or every level when it did not say. A missing account returns `404`.
A `409` indicates `duplicate_label`, `duplicate_model` or `account_unavailable`.
To remove a saved choice, send `DELETE /api/local/model-router/provider/{id}`
with the choice ID. This leaves its account and other models in place.
Removing the original account first returns `409 models_attached`.

To put a new key in the place of the saved one, send only `api_key` to
`PUT /api/local/model-router/provider/{id}/key`. The name, the models and the default stay, and no answer contains the key. The code `no_saved_key` means that Eva does not keep a key for this account.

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

### What is left, handovers and work copies

None of these routes asks a model. Text that looks like a secret is hidden before it is returned.

- `GET /api/local/work-sessions/{id}/left` returns `reported_at`, `done`, `done_count`, `left`, `left_count`, `waiting`, `next` and `work_copy`. `reported_at` is null when the agent never reported tasks. `work_copy` says why an ended session's folder was kept, or is null. The session list has a `left` map with the same facts by session ID.
- `GET /api/local/work-sessions/{id}/handover` returns `notes` (`goal`, `decisions`, `next`), `notes_from` (`agent` or `first_message`), `text`, `hidden`, `file_name` and `ask`, the message that asks the agent to write the notes. `POST` the same path with changed notes to get a new checked preview. Nothing is stored.
- `GET /api/local/work-copies` returns `copies`, `total_bytes`, `finished` (`count`, `bytes`), `others` (copies that Eva did not make), `removed` (what `undo` can bring back) and `cleanup`. `?pulls=true` also asks GitHub, through `gh`, whether pull requests are merged. A copy names its session, folder, branch, age, size, `state` (`in_use`, `kept` or `finished`) with `why`, the `reason` that something in it would be lost, up to 12 names each in `changed`, `ignored`, `rebuilt` (ignored files that a tool can make again) and `commits`, and a `stamp`. When the folders do not answer within 8 seconds (60 with `pulls`), for example because macOS asks whether Eva may read one, the answer is HTTP 503 with the code `still_looking`. Eva never looks twice at the same time.
- `POST /api/local/work-copies/{id}/remove` with that `stamp` deletes the copy of an ended session. HTTP 409 means the session is still open or the folder changed since you read it.
- `GET /api/local/work-copies/finished` returns the number and size of finished copies from the last look. `POST /api/local/work-copies/remove-finished` with `ids` and `pulls` checks each copy again and removes the ones that are still finished; `kept` names the others with a reason.
- `POST /api/local/work-copies/{id}/undo` brings a removed copy back at its last commit.
- `GET` and `POST /api/local/work-copies/cleanup` read and save `mode` (`off`, `ask` or `auto`), `days` and `remove_branch`.

### Recordings, only for older phone apps

Eva no longer takes recordings from the phone. `GET /api/recordings` stays for phone apps from before that and always answers with an empty list, also when older recordings lie in the data folder:

```json
{ "recordings": [], "next_cursor": null }
```

For the same apps, `recordings` in `GET /api/overview` stays with `enabled` as `false` and every count as `0`, and `origin` of a run stays `null`. `GET /api/health` no longer names `recordings` in `features`. Every other address under `/api/recordings` answers HTTP 410 with `error`, a sentence, and `code` `taken_out`, so an upload is refused. `/api/local/release-plans` and everything under it answer the same way, for a page of an older Eva that is still open. Do not build on any of this.

### Trust modes

`GET /api/local/presets` lists the trust modes with whether this computer's safety level allows them. `reason` is present only when `allowed` is `false`. At the Safe level:

```json
"trust_modes": [
  { "id": "strict", "label": "Ask for everything", "description": "Asks before every change and command.", "allowed": true },
  { "id": "ask", "label": "Ask for changes", "description": "Runs tests and reads on its own. Asks before edits and other commands.", "allowed": false, "reason": "Needs the Balanced level. This computer is at the Safe level. Raise it at the computer with: eva level balanced" },
  { "id": "edits", "label": "Accept edits", "description": "Edits files in the project and tests alone. Asks before other commands.", "allowed": false, "reason": "Needs the Balanced level. This computer is at the Safe level. Raise it at the computer with: eva level balanced" },
  { "id": "experienced_engineer", "label": "Smart", "description": "Works on its own inside the project. Asks before pushing, deleting, installing, network writes, secrets, or anything outside the project.", "allowed": false, "reason": "Needs the Balanced level. This computer is at the Safe level. Raise it at the computer with: eva level balanced" }
]
```

`ask`, `edits` and `experienced_engineer` need Balanced; `strict` works at every level. A new session without `trust_mode` uses the project's saved profile, else `experienced_engineer` at Balanced and Turbo and `strict` at Safe. The absence of a measured judge keeps the same default. See [docs/safety.md](safety.md#work-session-policy-engine) for what each mode asks about.

Codex, Claude Code and FreeHand cannot ask Eva before a step. `agent_access` in the same reply lists what each of them offers, with the same fields. A session has the label of its choice in `access`, for example `Read only`. It also has `current_model` and `current_effort` (what the agent last reported, or empty) and `archived`.

Send `session_only: true` to leave the project profile untouched. `session_turbo: true` in the presets response means `trust_mode: "turbo"` requires the same owner check as `allow_everything` and the Turbo computer level. Use one field or the other. Neither launch saves a project default. Turbo grants run over a Smart base mode. Read `everything` on the session's `/access` endpoint for the active grant. A launch with unsupported access fails instead of substituting a program's own permissions.

### Approval requests

`approval_request` events and the `pending_approvals` of a session carry, next to `title` and `detail` (OMP's dialog text, unchanged):

- `command` — the bare shell command for shell tools, without OMP's `Command:` prefix and notes; several lines are kept. `null` for other tools.
- `path` — the file an edit or write touches. `null` when there is none.
- `summary` — one plain line, such as ``Run `cargo test` ``, `Edit notes.py` or `Write src/lib.rs`.
- `reason` — why Eva asks; `irreversible: true` when the step cannot be undone and asks every time.
- `whole_change` — for a change of a file in a session of Eva Native, `{"file", "rows"}` with every line that comes or goes. Only in `pending_approvals`, never in the event. It is missing when the lines cannot be known before, when there are more than 2,000, or when they cannot be shown without a value that Eva hides. The card of a chat has the same in its details.
- `folder` — where a command runs. `covered` — whether [Allowing everything](#allowing-everything-for-one-chat-or-work-session) answers this request.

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

---

## Speech for the message box

A page records what the person says and Eva writes it down. The types are in `crates/eva-voice/src/wire.rs`, with an example of each answer in `crates/eva-voice/fixtures/http.json`. Changes need the `Origin` of this Eva or none. An older Eva answers 404 to `GET /api/voice`. What does the work is described in [What writes down your speech](voice-engines.md).

- `GET /api/voice` — whether speech works here. It looks at the computer at most every 10 seconds, or every 2 while nothing can write speech down, and answers within half a second with what is known.

```json
{
  "ready": false,
  "words": "end",
  "computer": "gpu-box",
  "languages": ["en", "sv"],
  "knows": ["de", "en", "sv", "tr"],
  "setup": { "state": "offer", "bytes": 584454903, "done": 0, "why": "", "may": true, "better": false },
  "limits": { "seconds": 600, "piece_bytes": 48000 }
}
```

  `?for=en,sv` names the languages of the page. They count for what is offered as long as the person chose none. `words` is `live` when words come while the person speaks. `languages` is what the person chose, or empty. `setup` is `null` when nothing is missing or nothing can be got here; it can also be there while `ready` is true. Its `better` is then `true` when only the engine that hears English better is missing. Its `state` is `offer`, `running` or `failed`. `why` is a sentence: why the download failed, or that the speech server you named in `speech_url` does not answer. `may` is false for a phone or a page behind a proxy.
- `PUT /api/voice/languages` — `{"languages": ["en", "sv"]}`, one to five codes. Regions and doubles are dropped.
- `POST /api/voice/setup` — start the download, or go on with it. Answers like `GET /api/voice` and takes the same `?for=`. Only from this computer.
- `DELETE /api/voice` — stop the helpers for speech and a download that runs, so that their files can be taken away, as `eva batteries remove` does. Only from this computer. 204.
- `DELETE /api/voice/setup` — stop it. What is here already stays for the next time.
- `POST /api/voice/takes` — `{"languages": ["en"], "hints": ["demo-repo"]}` begins a recording and answers `{"id": "…"}`. Hints are names that may be spoken, up to 60 with up to 40 letters each. A name whose letters were all heard is written as it stands there. Four recordings can be written down at once.
- `POST /api/voice/takes/{id}/sound?from=<byte>` — sound as 16 bit samples, little endian, 16,000 a second, one channel, up to 48,000 bytes. `from` is the byte of the recording where the piece begins. A piece may be sent twice. Answers `{"next": 96000, "committed": "…", "live": "…"}`: `committed` only grows, `live` may change.
- `POST /api/voice/takes/{id}/end` — the whole text: `{"text": "…", "language": "en", "sound_ms": 4200, "took_ms": 640}`. It answers within a minute and may be asked for again.
- `DELETE /api/voice/takes/{id}` — drop it. Always 204.

A recording is at most 10 minutes long. One without a request for 20 seconds is dropped. A refusal is `{"error": "<a sentence>", "code": "…"}`:

| Status | `code` | Meaning |
|---|---|---|
| 400 | `bad_sound`, `bad_languages` | The body is not what the route takes. |
| 403 | `not_here` | The setup was asked for from a phone or through a proxy. |
| 404 | `no_take` | The recording has ended or was dropped. |
| 409 | `gap` | Sound is missing before this piece. `next` is the byte to go on from. |
| 403 | `invalid_origin` | The request came from another address than the one that reaches Eva. |
| 409 | `not_ready`, `setup_running` | Nothing here can write speech down now. |
| 413 | `too_long` | More than 10 minutes. |
| 429 | `busy` | Four recordings are being written down. |
| 502, 504 | `away`, `slow` | The speech engine does not answer, or not in time. `end` may be asked for again after `away`. |
