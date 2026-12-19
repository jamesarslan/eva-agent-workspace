---
name: eva-context-hygiene
description: "Keep long FreeHand sessions fast and focused by safely pruning oversized stale outputs in $FREEHAND_SESSION/transcript.json."
license: LicenseRef-MITNC-1.0
metadata:
  source: eva
  version: "0.1.0"
---

## When to use

- Mid-way through a long session after large build logs, test dumps, HTML/JSON captures, or superseded file reads inflate context.
- After finishing a major milestone and before starting the next phase or final verification pass.
- Whenever context usage grows large even with compaction enabled.

## How FreeHand stores transcripts and raw outputs

FreeHand gives you `$FREEHAND_SESSION`:

- `$FREEHAND_SESSION/transcript.json`: the active message history loaded for the next model turn. FreeHand detects edits to this file after a bash tool call and emits a `context_edit` event.
- `$FREEHAND_SESSION/log/outputs/`: full archived raw stdout/stderr files (`tNNN_cK.txt`) preserved on disk even after you trim `transcript.json`.

Because raw outputs remain on disk in `log/outputs/`, pruning stale verbose tool results in `transcript.json` loses zero auditability while reclaiming tens of thousands of tokens.

## Safe pruning workflow

1. **Measure first**: inspect transcript size and locate the biggest old tool results without printing the entire file:

```bash
ls -lh "$FREEHAND_SESSION/transcript.json"
python3 - <<'PY'
import json, os
path = os.path.join(os.environ["FREEHAND_SESSION"], "transcript.json")
data = json.load(open(path, encoding="utf-8"))
msgs = data if isinstance(data, list) else data.get("messages", [])
sized = []
for idx, msg in enumerate(msgs):
    raw = json.dumps(msg, ensure_ascii=False)
    if len(raw) > 4000:
        sized.append((idx, msg.get("role"), len(raw)))
for row in sized:
    print(row)
PY
```

2. **Prune conservatively and atomically**:
   - Never delete the opening `<context>` / user requirements or the most recent turns.
   - Never remove a `tool_call` or `tool_result` entry in a way that breaks call/result pairing; instead, replace only the oversized text payload inside old `tool_result` content with a concise 1 to 3 line summary plus the saved log path (for example: `[pruned 38KB cargo build log; exit=0; full output in $FREEHAND_SESSION/log/outputs/t004_c1.txt]`).
   - Preserve exact facts you still need: file paths, failing line numbers, error codes, and user decisions.
   - Write to `$FREEHAND_SESSION/transcript.json.tmp`, validate that `json.load` succeeds and the top-level structure matches, then atomically replace via `os.replace`.

3. **Verify after editing**: confirm the new byte size and valid JSON before moving on to the next task.

## What never to prune

- Unresolved user instructions, constraints, or answers from `eva_ask_user`.
- Active error messages or stack traces you have not fixed yet.
- Anything in `$FREEHAND_SESSION/.state/` or `$FREEHAND_HOME/auth.json`.
