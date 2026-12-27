# Chat Stream Contract

`POST /api/dots/{id}/chat/stream` returns `text/event-stream` (`x-accel-buffering: no`).
Every 10 seconds while a turn is open, the daemon sends an SSE comment `: ping` so
proxies do not drop an idle stream.

Every non-comment frame has an `event:` name and a JSON object in `data:`. A turn emits
one `started` event once the question is saved, zero or more `activity`, `status`, `step`,
`again`, `gauges` and `delta` events, and then one terminal `reply` or `error` event.

`GET /api/dots/{id}/chat/live?thread_id=` sends the same events for an answer that is already
running, with all text written so far in the first `delta`. With nothing running it sends one
`idle` event (`{ "running": false }`) instead; `running` is `true` when the answer runs without
live text.

## Events

Fields listed under **Promised fields** are always present on that event and readers may
rely on them. Fields listed under **Optional fields** appear only when relevant.

| Event | Promised fields | Optional fields | Meaning |
| --- | --- | --- | --- |
| `started` | `turn_id`, `message_id` | — | The question is saved and the answer is starting. `message_id` is the number of the saved question, or `null` when it is not known. |
| `activity` | `turn_id`, `dot_id`, `thread_id`, `seq`, `state`, `running`, `outcome`, `step`, `tool`, `model`, `source`, `started_at`, `quiet_since`, `recent` | `approval_id`, `tokens` | Current turn state snapshot (`queued`, `model`, `tool`, `approval`, `done`, `failed`). `approval_id` is sent only while `state` is `approval`. `tokens` is sent on the last snapshot when every model reply of the turn reported its tokens. |
| `status` | `stage`, `text` | `model`, `approval_id` | Short progress update while the turn runs. `approval_id` is sent when `stage` is `approval`; `model` is sent on other stages when known. |
| `delta` | `delta`, `text` | — | Streamed piece of the assistant's answer. Both `delta` and `text` carry the same string so older and newer clients read the same value. |
| `step` | `id`, `state`, `kind`, `label` | `ms`, `note`, `path`, `added`, `removed` | A step of the agent. It comes twice with the same `id`: when the step begins and when it is over. The same step done again has another `id`. It never holds the text of a file or what a command printed. |
| `again` | `why`, `try`, `of` | — | The answer broke off and starts again. The text since the last step does not count any more. |
| `gauges` | `tokens`, `turn` | `model`, `effort`, `context`, `reading`, `speed`, `cost`, `spend`, `turn_spend`, `cost_unknown`, `place`, `limits` | The numbers of the conversation, when they change and about once a second at most while the model reads or writes. What is not known is left out. |
| `reply` | `reply`, `notices`, `tools_used`, `adc_needs_reauth` | `tools_used_omitted` | Terminal success event. `reply` is the saved message object; `tools_used_omitted` is sent when tool entries were capped. |
| `error` | `error` | — | Terminal failure event carrying a plain-text error message. |

## Nested shapes

- `activity.recent[]`: `{ "label", "kind", "secs" }` (up to 4 finished steps, newest first; `secs` may be `null`).
- `step.state`: `running`, then `done`, `failed` or `refused`. `step.kind`: `read`, `search`, `change`, `run`, `web`, `app`, `helper`, `own` or `other`. A step of the kind `own` is seen in another way, such as a change of the plan. `label` says what was done, as in "Ran cargo test"; `note` says what came of it, as in "ended with 101" or "you said no". `ms` is the time until the step was over, with the time that a question was open. `added` and `removed` count lines.
- `gauges.tokens`, `gauges.turn`: `{ "read", "reused", "written", "requests" }`, of the conversation since this Eva started and of this turn. `reused` is what the service had kept.
- `gauges.context`: `{ "used", "room", "window", "about", "of" }` in tokens. At `room` Eva makes the conversation shorter; `window` is the most that the model holds. `about` is `true` when Eva counted and not the model.
- `gauges.reading`: `{ "done", "total" }`, how much of the text a llama.cpp server has read. `gauges.speed`: `{ "per_second", "live" }`.
- `gauges.cost`: `{ "kind", "dollars" }` with the kind `free`, `plan`, `price`, `up_to` or `about`. `gauges.place`: `{ "taken", "of", "line" }`, the places of the model server that this Eva uses.
- `gauges.spend` covers the conversation. `gauges.turn_spend` covers just this turn. Both keep `paid` (API charges in dollars) separate from `plan_worth` (an estimate at list prices for work covered by a plan). Never add them together.
- Each object can mark `paid_used`, `plan_used` and `free`. A figure with `paid_up_to` or `plan_up_to` is an upper bound. When a price is missing, `paid_unknown` or `plan_unknown` replaces the corresponding figure. `gauges.cost_unknown` flags a model with no known price. Missing prices do not mean zero cost.
- `reply.reply`: `{ "id", "dot_id", "thread_id", "sender", "model_used", "content", "notices", "created_at" }`, plus optional `tools_used` and `tools_used_omitted` when non-empty/non-zero.
- `reply.notices[]`: `{ "kind", "text" }`, plus optional `connect` and `data` for a card. See [Cards under an answer](api-newer.md#cards-under-an-answer).
- `reply.tools_used[]`: `{ "name", "summary", "duration_ms", "failed" }`.
