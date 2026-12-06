# Chat Stream Contract

`POST /api/dots/{id}/chat/stream` returns `text/event-stream` (`x-accel-buffering: no`).
Every 10 seconds while a turn is open, the daemon sends an SSE comment `: ping` so
proxies do not drop an idle stream.

Every non-comment frame has an `event:` name and a JSON object in `data:`. A turn emits
zero or more `activity`, `status`, and `delta` events, followed by one terminal `reply`
or `error` event.

## Events

Fields listed under **Promised fields** are always present on that event and readers may
rely on them. Fields listed under **Optional fields** appear only when relevant.

| Event | Promised fields | Optional fields | Meaning |
| --- | --- | --- | --- |
| `activity` | `turn_id`, `dot_id`, `thread_id`, `seq`, `state`, `running`, `outcome`, `step`, `tool`, `model`, `source`, `started_at`, `quiet_since`, `recent` | `approval_id` | Current turn state snapshot (`queued`, `model`, `tool`, `approval`, `done`, `failed`). `approval_id` is sent only while `state` is `approval`. |
| `status` | `stage`, `text` | `model`, `approval_id` | Short progress update while the turn runs. `approval_id` is sent when `stage` is `approval`; `model` is sent on other stages when known. |
| `delta` | `delta`, `text` | — | Streamed piece of the assistant's answer. Both `delta` and `text` carry the same string so older and newer clients read the same value. |
| `reply` | `reply`, `notices`, `tools_used`, `adc_needs_reauth` | `tools_used_omitted` | Terminal success event. `reply` is the saved message object; `tools_used_omitted` is sent when tool entries were capped. |
| `error` | `error` | — | Terminal failure event carrying a plain-text error message. |

## Nested shapes

- `activity.recent[]`: `{ "label", "kind", "secs" }` (up to 4 finished steps, newest first; `secs` may be `null`).
- `reply.reply`: `{ "id", "dot_id", "thread_id", "sender", "model_used", "content", "notices", "created_at" }`, plus optional `tools_used` and `tools_used_omitted` when non-empty/non-zero.
- `reply.notices[]`: `{ "kind", "text" }`.
- `reply.tools_used[]`: `{ "name", "summary", "duration_ms", "failed" }`.
