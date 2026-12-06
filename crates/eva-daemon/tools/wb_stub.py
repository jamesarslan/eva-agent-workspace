#!/usr/bin/python3 -I
"""Controllable STUB Workbench CLI for eva-d v0.9.1 tests. Never touches real Workbench runs.

Every call is appended to wb-calls.jsonl next to this file ({"t", "pid", "phase": "start"|"end", "argv", "exit"}).
Behaviour comes from control.json next to this file (re-read on every call):
  {"digest": [<watch-events items>], "instances": [<status rows>],
   "runs": {"run-x": {"sleep": 20, "exit": 0}}, "watch_fail": false}
`approve|reject <run>`: sleeps `sleep` seconds, then exits with `exit` (default 0 after 0 s).
"""
import json, os, sys, time
HERE = os.path.dirname(os.path.abspath(__file__))
LOG = os.path.join(HERE, "wb-calls.jsonl")
args = sys.argv[1:]

def log(**kw):
    kw.update(t=time.strftime("%Y-%m-%dT%H:%M:%S"), pid=os.getpid(), argv=args)
    with open(LOG, "a") as f:
        f.write(json.dumps(kw) + "\n")

try:
    ctl = json.load(open(os.path.join(HERE, "control.json")))
except Exception:
    ctl = {}
log(phase="start")
code = 0
if args[:1] == ["--version"]:
    print("wb 1.9.1 (eva-v0910 test stub)")
elif args[:1] == ["status"]:
    print(json.dumps({"instances": ctl.get("instances", []), "version": "1.9.1-stub"}))
elif args[:1] == ["watch-events"]:
    if ctl.get("watch_fail"):
        print("stub: watch-events failing on purpose", file=sys.stderr)
        code = 2
    else:
        print(json.dumps({"digest": ctl.get("digest", [])}))
elif args[:1] == ["doctor"]:
    print(json.dumps({"stub": True}))
elif args[:1] in (["approve"], ["reject"]) and len(args) > 1:
    spec = ctl.get("runs", {}).get(args[1], {})
    time.sleep(float(spec.get("sleep", 0)))
    code = int(spec.get("exit", 0))
    # Log first: if eva-d died meanwhile, its end of the pipe is gone and printing fails.
    log(phase="end", exit=code)
    try:
        if code == 0:
            print(f"stub wb: {args[0]} {args[1]} ok", flush=True)
        else:
            print(f"stub wb: {args[1]} is not awaiting approval", file=sys.stderr, flush=True)
    except BrokenPipeError:
        pass
    sys.exit(code)
else:
    print(json.dumps({"stub": True, "argv": args}))
log(phase="end", exit=code)
sys.exit(code)
