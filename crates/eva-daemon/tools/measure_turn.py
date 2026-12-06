#!/usr/bin/env python3
"""Times one chat turn over the SSE stream of an eva-d TEST instance (stdlib only).

usage: measure_turn.py <base url> <dot> <message> [--thread ID] [--save events.jsonl]
Prints every event with its offset in seconds, then a summary line.
"""
import argparse
import json
import time
import urllib.request

ap = argparse.ArgumentParser()
ap.add_argument("base")
ap.add_argument("dot")
ap.add_argument("message")
ap.add_argument("--thread", default="")
ap.add_argument("--save")
a = ap.parse_args()

req = urllib.request.Request(
    f"{a.base}/api/dots/{a.dot}/chat/stream",
    data=json.dumps({"message": a.message, "thread_id": a.thread}).encode(),
    headers={"Content-Type": "application/json", "Accept": "text/event-stream"},
    method="POST",
)
t0 = time.time()
events, ev, data = [], None, []
with urllib.request.urlopen(req, timeout=900) as r:
    for raw in r:
        line = raw.decode().rstrip("\n")
        if line.startswith("event: "):
            ev = line[7:]
        elif line.startswith("data: "):
            data.append(line[6:])
        elif line == "":
            if ev and data:
                d = json.loads("\n".join(data))
                events.append({"t": round(time.time() - t0, 1), "event": ev, "data": d})
                if ev == "status":
                    print(f"{events[-1]['t']:7.1f}s status   [{d['stage']}] {d['text']}" + (f"  ({d['model']})" if d.get("model") else ""), flush=True)
                elif ev == "activity":
                    print(f"{events[-1]['t']:7.1f}s activity {d['state']}: {d['step']}" + (f"  recent={[x['label'] for x in d['recent']]}" if d["recent"] else ""), flush=True)
                else:
                    print(f"{events[-1]['t']:7.1f}s {ev}", flush=True)
            ev, data = None, []
total = round(time.time() - t0, 1)
term = events[-1] if events else {}
model = term.get("data", {}).get("reply", {}).get("model_used") if term.get("event") == "reply" else None
content = term.get("data", {}).get("reply", {}).get("content", "") if term.get("event") == "reply" else term.get("data")
print(json.dumps({"total_s": total, "terminal": term.get("event"), "model_used": model, "chars": len(content or ""),
                  "activity_events": sum(1 for e in events if e["event"] == "activity"),
                  "status_events": sum(1 for e in events if e["event"] == "status")}))
print("--- reply ---")
print((content or "")[:1500] if isinstance(content, str) else content)
if a.save:
    with open(a.save, "w") as f:
        for e in events:
            f.write(json.dumps(e) + "\n")
