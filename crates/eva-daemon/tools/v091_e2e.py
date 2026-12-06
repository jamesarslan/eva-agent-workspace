#!/usr/bin/env python3
"""eva-d v0.9.1 end-to-end checks on the isolated test instance (127.0.0.1:4318).

Everything around eva-d is fake: Telegram Bot API + model (tools/fake_telegram.py on 4326/4327),
Workbench CLI (wb_stub.py, call log wb-calls.jsonl), omp (fake_omp_ctl.sh), MCP servers
(tools/fake_mcp.py on 4328; 4329 is a closed port). No paid model calls.

  python3 tools/v091_e2e.py [approvals] [routines] [connectors]
"""
import datetime
import json
import os
import subprocess
import sys
import tempfile
import threading
import time
import urllib.error
import urllib.request

W = os.environ.get("EVA_TEST_WORK") or os.path.join(tempfile.gettempdir(), "eva-test-work")
HOME = W + "/home-e2e"
EVA, TG, MCP = "http://127.0.0.1:4318", "http://127.0.0.1:4326", "http://127.0.0.1:4328"
ENV = ["EVA_TELEGRAM_BOT_TOKEN=123:fake", f"EVA_OMP_MCP_CONFIG={W}/mcp-test.json", f"FAKE_OMP_CTL={W}/omp-ctl"]
RESULTS = []


def http(method, path, body=None, headers=None, base=EVA, timeout=90):
    data = None if body is None else json.dumps(body).encode()
    h = {"Content-Type": "application/json"}
    h.update(headers or {})
    req = urllib.request.Request(base + path, data=data, headers=h, method=method)
    try:
        with urllib.request.urlopen(req, timeout=timeout) as r:
            return r.status, json.loads(r.read() or b"null")
    except urllib.error.HTTPError as e:
        raw = e.read()
        try:
            return e.code, json.loads(raw or b"null")
        except ValueError:
            return e.code, raw.decode(errors="replace")
    except Exception as e:  # connection reset when the daemon is killed mid-request
        return 0, str(e)


def check(name, cond, detail=""):
    RESULTS.append((name, bool(cond)))
    print(("PASS " if cond else "FAIL ") + name + (("  — " + detail) if detail else ""), flush=True)


def show(label, obj):
    print("    " + label + ": " + (json.dumps(obj, ensure_ascii=False) if not isinstance(obj, str) else obj), flush=True)


def ctl(*a):
    return subprocess.run([W + "/ctl.sh", *a], capture_output=True, text=True).stdout.strip()


def wait_up():
    for _ in range(100):
        s, _ = http("GET", "/api/health", timeout=2)
        if s == 200:
            return
        time.sleep(0.2)
    raise SystemExit("eva-d did not come up")


def start():
    print("    " + ctl("start", HOME, *ENV), flush=True)
    wait_up()


def write_cfg(hour=None, minute=None, window=120, timeout=900):
    now = datetime.datetime.now(datetime.timezone.utc)
    if hour is None:
        far = now + datetime.timedelta(hours=12)
        hour, minute = far.hour, far.minute
    t = open(HOME + "/eva.base.toml").read()
    t = t.replace("__HOUR__", str(hour)).replace("__MIN__", str(minute)).replace("__WINDOW__", str(window)).replace("__TIMEOUT__", str(timeout))
    open(HOME + "/eva.toml", "w").write(t)


def stub_ctl(**kw):
    path = W + "/wb-stub/control.json"
    try:
        c = json.load(open(path))
    except Exception:
        c = {}
    c.update(kw)
    json.dump(c, open(path, "w"))


def add_run(run, sleep=0, exit=0, category="pending_approval"):
    path = W + "/wb-stub/control.json"
    c = json.load(open(path)) if os.path.exists(path) else {}
    c.setdefault("runs", {})[run] = {"sleep": sleep, "exit": exit}
    if not any(d["run_id"] == run for d in c.get("digest", [])):
        c.setdefault("digest", []).append({"dedupe_key": "e2e-" + run, "category": category, "run_id": run, "repo": "demo-repo", "reason": f"Ready to merge ({run})"})
    json.dump(c, open(path, "w"))


def set_run(run, **kw):
    path = W + "/wb-stub/control.json"
    c = json.load(open(path))
    c["runs"][run].update(kw)
    json.dump(c, open(path, "w"))


def wb_log():
    try:
        return [json.loads(l) for l in open(W + "/wb-stub/wb-calls.jsonl")]
    except FileNotFoundError:
        return []


def wb_starts(run):
    return [e for e in wb_log() if e.get("phase") == "start" and e["argv"][:1] in (["approve"], ["reject"]) and e["argv"][1:2] == [run]]


def omp(sleep, mode="ok"):
    open(W + "/omp-ctl", "w").write(f"SLEEP={sleep}; MODE={mode}\n")


def tg_calls():
    return http("GET", "/_calls", base=TG)[1]


def tg_reset():
    http("POST", "/_reset", {}, base=TG)


def tg_press(data, mid, user=111):
    http("POST", "/_inject", {"callback_query": {"id": "cb%d" % int(time.time() * 1e6), "from": {"id": user}, "data": data, "message": {"message_id": mid, "chat": {"id": 111}, "text": "notice"}}}, base=TG)


def sends():
    return [c for c in tg_calls() if c["method"] == "sendMessage" and c["error"] is None]


def wait(pred, timeout=40, what="condition", every=0.3):
    end = time.time() + timeout
    while time.time() < end:
        r = pred()
        if r:
            return r
        time.sleep(every)
    raise AssertionError("timed out waiting for " + what)


def card_for(run):
    def find():
        s, v = http("GET", "/api/approvals?status=all")
        return next((c for c in v.get("approvals", []) if run in c["title"]), None) if s == 200 else None
    return wait(find, 30, "card for " + run)


def detail(card_id):
    return http("GET", f"/api/approvals/{card_id}")[1]["approval"]


def tg_card_msg(run):
    return wait(lambda: next((c for c in sends() if run in c["body"]["text"] and c["body"].get("reply_markup", {}).get("inline_keyboard")), None), 30, "telegram card " + run)


def runs(routine, limit=50):
    return http("GET", f"/api/routines/runs?routine={routine}&limit={limit}")[1]["runs"]


def notices():
    return [c for c in sends() if "didn't run" in c["body"]["text"]]


# -------------------------------------------------------------------------------------------------
def approvals():
    print("\n== 1. Approvals that execute exactly once ==", flush=True)
    # 1a. Concurrent double decision: iPhone app (HTTP) and Telegram confirm at the same moment.
    add_run("run-dbl", sleep=4)
    c = card_for("run-dbl")
    show("pending card execution", c["execution"])
    msg = tg_card_msg("run-dbl")
    out = {}
    minute = int(time.time() // 60)
    t1 = threading.Thread(target=lambda: out.__setitem__("http", http("POST", f"/api/approvals/{c['id']}/decide", {"decision": "approve"}, {"X-Eva-Client": "ios"})))
    t2 = threading.Thread(target=lambda: tg_press(f"ap:{c['id']}:cy{minute}", msg["result"]["message_id"]))
    t1.start(); t2.start(); t1.join(); t2.join()
    edits = wait(lambda: [x for x in tg_calls() if x["method"] == "editMessageText" and x["body"].get("message_id") == msg["result"]["message_id"]
                          and ("via Telegram" in x["body"]["text"] or "Nothing was done this time" in x["body"]["text"])], 30, "telegram outcome")
    d = detail(c["id"])
    show("HTTP (ios) answer", {"code": out["http"][0], "status": out["http"][1].get("status"), "code_field": out["http"][1].get("code"), "error": out["http"][1].get("error")})
    show("Telegram final edit", edits[-1]["body"]["text"].split("\n")[-1])
    show("execution after", d["execution"])
    check("concurrent iOS + Telegram decision: the stub ran `wb approve run-dbl` exactly once", len(wb_starts("run-dbl")) == 1, str([e["argv"] for e in wb_starts("run-dbl")]))
    loser_http = out["http"][0] == 409
    check("the loser is told who won (409 naming Telegram, or Telegram card naming the iPhone app)",
          (loser_http and out["http"][1]["decided_via"] == "telegram" and "from Telegram" in out["http"][1]["error"]) or
          (not loser_http and "from the iPhone app" in edits[-1]["body"]["text"]))
    check("card ends executed / execution done with decided_via set", d["status"] == "executed" and d["execution"]["state"] == "done" and d["execution"]["decided_via"] in ("ios", "telegram"))

    # Three HTTP clients at once.
    add_run("run-tri", sleep=3)
    c = card_for("run-tri")
    res = []
    ths = [threading.Thread(target=lambda v=v: res.append(http("POST", f"/api/approvals/{c['id']}/decide", {"decision": "approve"}, {"X-Eva-Client": v}))) for v in ("ios", "dashboard", "telegram")]
    [t.start() for t in ths]; [t.join() for t in ths]
    codes = sorted(r[0] for r in res)
    show("three clients", codes)
    check("three simultaneous decisions: one 200, two 409, one execution", codes == [200, 409, 409] and len(wb_starts("run-tri")) == 1)

    # 1b. Idempotency-Key replay (after completion and while in flight).
    add_run("run-idem", sleep=1)
    c = card_for("run-idem")
    s1, b1 = http("POST", f"/api/approvals/{c['id']}/decide", {"decision": "approve"}, {"Idempotency-Key": "k-1"})
    s2, b2 = http("POST", f"/api/approvals/{c['id']}/decide", {"decision": "approve"}, {"Idempotency-Key": "k-1"})
    show("first", {"code": s1, "status": b1["status"], "exec_result": b1["exec_result"]})
    show("replay", {"code": s2, "idempotent_replay": b2.get("idempotent_replay"), "status": b2["status"], "state": b2["execution"]["state"]})
    check("idempotency replay after completion returns the result without executing again", s1 == 200 and s2 == 200 and b2.get("idempotent_replay") is True and len(wb_starts("run-idem")) == 1)
    add_run("run-idem2", sleep=5)
    c = card_for("run-idem2")
    first = {}
    t = threading.Thread(target=lambda: first.__setitem__("r", http("POST", f"/api/approvals/{c['id']}/decide", {"decision": "decline"}, {"Idempotency-Key": "k-2"})))
    t.start(); time.sleep(1.5)
    s3, b3 = http("POST", f"/api/approvals/{c['id']}/decide", {"decision": "decline"}, {"Idempotency-Key": "k-2"})
    t.join()
    show("replay in flight", {"code": s3, "replay": b3.get("idempotent_replay"), "state": b3["execution"]["state"], "label": b3["execution"]["label"]})
    s4, b4 = http("POST", f"/api/approvals/{c['id']}/decide", {"decision": "approve"}, {"Idempotency-Key": "k-2"})
    check("replay while the command runs: 202 'Running…', still one `wb reject` call; first answer 200 declined",
          s3 == 202 and b3["execution"]["label"] == "Running…" and first["r"][0] == 200 and first["r"][1]["status"] == "declined" and len(wb_starts("run-idem2")) == 1)
    check("the same key for a different decision is refused (422)", s4 == 422, str(b4))

    # 1c. Non-zero exit vs failed to start; explicit retry from failed.
    add_run("run-fail", exit=3)
    c = card_for("run-fail")
    s, b = http("POST", f"/api/approvals/{c['id']}/decide", {"decision": "approve"})
    show("non-zero exit", {"code": s, "code_field": b.get("code"), "status": b["status"], "execution": {k: b["execution"][k] for k in ("state", "label", "exit_code", "reason", "output_excerpt")}})
    check("non-zero exit -> 502 not_run, card back to pending, exit code + output kept", s == 502 and b["code"] == "not_run" and b["status"] == "pending" and b["execution"]["exit_code"] == 3)
    set_run("run-fail", exit=0)
    s, b = http("POST", f"/api/approvals/{c['id']}/execution/retry", headers={"Idempotency-Key": "r-1"})
    check("explicit run again from failed executes once more and is done", s == 200 and b["execution"]["state"] == "done" and b["execution"]["attempt"] == 2 and len(wb_starts("run-fail")) == 2)
    add_run("run-nostart")
    c = card_for("run-nostart")
    os.chmod(W + "/wb-stub/wb", 0o644)
    try:
        s, b = http("POST", f"/api/approvals/{c['id']}/decide", {"decision": "approve"})
    finally:
        os.chmod(W + "/wb-stub/wb", 0o755)
    show("failed to start", {"code": s, "status": b["status"], "state": b["execution"]["state"], "exit_code": b["execution"]["exit_code"], "reason": b["execution"]["reason"]})
    check("failed to start (not executable) -> failed 'Did not start … Nothing ran', no stub call, card pending",
          s == 502 and b["execution"]["reason"].startswith("Did not start") and b["status"] == "pending" and not wb_starts("run-nostart"))

    # 1d. Kill the daemon while the stub command sleeps -> uncertain on restart; never re-run on its own.
    add_run("run-kill", sleep=20)
    add_run("run-kill2", sleep=20)
    ck, ck2 = card_for("run-kill"), card_for("run-kill2")
    threading.Thread(target=lambda: http("POST", f"/api/approvals/{ck['id']}/decide", {"decision": "approve"}, {"X-Eva-Client": "ios"}), daemon=True).start()
    threading.Thread(target=lambda: http("POST", f"/api/approvals/{ck2['id']}/decide", {"decision": "approve"}, {"X-Eva-Client": "dashboard"}), daemon=True).start()
    wait(lambda: len(wb_starts("run-kill")) == 1 and len(wb_starts("run-kill2")) == 1, 15, "both commands started")
    mid = detail(ck["id"])
    show("mid-run", {"status": mid["status"], "state": mid["execution"]["state"], "label": mid["execution"]["label"]})
    print("    " + ctl("kill9"), flush=True)
    time.sleep(1)
    start()
    after = detail(ck["id"])
    show("after restart", {"status": after["status"], "execution": {k: after["execution"][k] for k in ("state", "label", "reason", "can_retry", "can_mark_done")}})
    check("killed mid-command -> uncertain 'May have run — check' after restart", after["status"] == "uncertain" and after["execution"]["state"] == "uncertain" and after["execution"]["label"] == "May have run — check")
    s, b = http("POST", f"/api/approvals/{ck['id']}/decide", {"decision": "approve"})
    check("a new decision on an uncertain card is refused (409) and runs nothing", s == 409 and len(wb_starts("run-kill")) == 1, b.get("error", ""))
    wait(lambda: [e for e in wb_log() if e.get("phase") == "end" and e["argv"][1:2] == ["run-kill"]], 30, "orphaned stub to finish")
    time.sleep(6)
    check("the orphaned stub command finished on its own and eva-d did not start it again", len(wb_starts("run-kill")) == 1 and len(wb_starts("run-kill2")) == 1)
    stub_ctl(instances=[{"instance_id": "run-kill", "status": "merging", "stage_label": "MERGE", "repo": "demo-repo"}, {"instance_id": "run-kill2", "status": "awaiting_approval", "stage_label": "AWAITING_APPROVAL", "repo": "demo-repo"}])
    s, b = http("GET", f"/api/approvals/{ck['id']}/execution/check")
    show("check run-kill", b["check"])
    s, b = http("POST", f"/api/approvals/{ck['id']}/execution/mark-done", headers={"X-Eva-Client": "ios"})
    check("mark as done after checking: executed, nothing ran", s == 200 and b["status"] == "executed" and b["execution"]["resolved_by"] and len(wb_starts("run-kill")) == 1, b["execution"].get("resolved_by", ""))
    s, b = http("GET", f"/api/approvals/{ck2['id']}/execution/check")
    show("check run-kill2", b["check"])
    set_run("run-kill2", sleep=0)
    s, b = http("POST", f"/api/approvals/{ck2['id']}/execution/retry", headers={"Idempotency-Key": "again-1", "X-Eva-Client": "dashboard"})
    s2, b2 = http("POST", f"/api/approvals/{ck2['id']}/execution/retry", headers={"Idempotency-Key": "again-1"})
    show("run again", {"code": s, "state": b["execution"]["state"], "attempt": b["execution"]["attempt"]})
    check("explicit run again from uncertain executes exactly once more (replay does not)", s == 200 and b["execution"]["state"] == "done" and s2 == 200 and b2.get("idempotent_replay") and len(wb_starts("run-kill2")) == 2)

    # 1e. Telegram: a command cut off by the time limit -> "May have run" with Check / Mark as done / Run again.
    add_run("run-tgslow", sleep=15)
    c = card_for("run-tgslow")
    msg = tg_card_msg("run-tgslow")
    mid = msg["result"]["message_id"]
    tg_press(f"ap:{c['id']}:cy{int(time.time() // 60)}", mid)
    e = wait(lambda: [x for x in tg_calls() if x["method"] == "editMessageText" and x["body"].get("message_id") == mid and "May have run" in x["body"]["text"]], 30, "uncertain telegram view")[-1]
    kb = [b["text"] for row in e["body"]["reply_markup"]["inline_keyboard"] for b in row]
    show("telegram after cut-off", {"text": e["body"]["text"].split("\n\n")[-1], "buttons": kb})
    check("Telegram says 'May have run — check the run before trying again.' with Check run / Mark as done / Run again…",
          "May have run — check the run before trying again." in e["body"]["text"] and kb == ["Check run", "Mark as done", "Run again…"])
    tg_reset()
    tg_press(f"ap:{c['id']}:k", mid)
    a = wait(lambda: [x for x in tg_calls() if x["method"] == "answerCallbackQuery"], 15, "check answer")[0]
    show("Check run answer", a["body"]["text"])
    set_run("run-tgslow", sleep=0)
    tg_press(f"ap:{c['id']}:r", mid)
    conf = wait(lambda: [x for x in tg_calls() if x["method"] == "editMessageText" and "Confirm: this runs" in x["body"]["text"]], 15, "run-again confirm")[-1]
    data = conf["body"]["reply_markup"]["inline_keyboard"][0][0]["callback_data"]
    tg_press(data, mid)
    fin = wait(lambda: [x for x in tg_calls() if x["method"] == "editMessageText" and "Approved and executed via Telegram" in x["body"]["text"]], 30, "run again result")[-1]
    check("Run again from Telegram (after confirm) executes once more", len(wb_starts("run-tgslow")) == 2, fin["body"]["text"].split("\n\n")[-1])


# -------------------------------------------------------------------------------------------------
def routines():
    print("\n== 2. Routines ==", flush=True)
    # 2a. Overlap: run now twice; the second is skipped and recorded; progress visible as a turn.
    omp(8)
    tg_reset()
    s1, b1 = http("POST", "/api/routines/morning_brief/run", headers={"Idempotency-Key": "rn-1"})
    s2, b2 = http("POST", "/api/routines/morning_brief/run")
    time.sleep(2)
    act = http("GET", "/api/dots/routines/activity?thread_id=morning_brief")[1]
    s3, b3 = http("POST", "/api/routines/morning_brief/run", headers={"Idempotency-Key": "rn-1"})
    show("run now", {"code": s1, "run": {k: b1["run"][k] for k in ("id", "trigger", "outcome")}})
    show("second run now", {"code": s2, "code_field": b2.get("code"), "error": b2.get("error"), "skipped": b2["skipped"]["outcome"]})
    show("activity mid-run", {k: act["activity"][k] for k in ("running", "state", "step")})
    check("a second start while the brief runs is skipped (409 already_running) and recorded as a skipped run", s1 == 202 and s2 == 409 and b2["skipped"]["outcome"] == "skipped")
    check("the routine's progress is visible like a chat turn (dot routines, thread morning_brief)", act["running"] is True and act["activity"]["state"] in ("tool", "model", "queued"))
    check("Run now replay with the same Idempotency-Key returns the same run", s3 == 200 and b3["idempotent_replay"] and b3["run"]["id"] == b1["run"]["id"])
    done = wait(lambda: next((r for r in runs("morning_brief") if r["id"] == b1["run"]["id"] and r["outcome"] != "running"), None), 60, "brief to finish")
    show("finished run", done)
    brief_msgs = [c for c in sends() if "Eva Executive Brief" in c["body"]["text"]]
    check("the brief ran once, was delivered once, lane recorded", done["outcome"] == "ok" and len(brief_msgs) == 1 and "via" in (done["lane"] or ""))

    # 2b. Timeout -> exactly one "didn't run" notice with Run now; the late result is never delivered.
    print("    " + ctl("stop"), flush=True)
    write_cfg(timeout=6)
    start()
    omp(12)
    tg_reset()
    s, b = http("POST", "/api/routines/morning_brief/run")
    rid = b["run"]["id"]
    r = wait(lambda: next((x for x in runs("morning_brief") if x["id"] == rid and x["outcome"] != "running"), None), 30, "timeout")
    s2, b2 = http("POST", "/api/routines/morning_brief/run")
    time.sleep(14)
    n = notices()
    show("timed-out run", {k: r[k] for k in ("outcome", "reason", "notified_at")})
    show("notice", n[0]["body"]["text"] if n else None)
    check("timed-out brief: outcome timed_out and exactly ONE notice 'Morning brief didn't run: …. Run now?' with a Run now button",
          r["outcome"] == "timed_out" and len(n) == 1 and n[0]["body"]["text"].endswith("Run now?") and n[0]["body"]["reply_markup"]["inline_keyboard"][0][0]["text"] == "Run now")
    check("while the abandoned work still ran, a new start was skipped (never two at once)", s2 == 409)
    check("the abandoned brief was never delivered", not [c for c in sends() if "Eva Executive Brief" in c["body"]["text"]])
    omp(1)
    btn = n[0]["body"]["reply_markup"]["inline_keyboard"][0][0]["callback_data"]
    tg_press(btn, n[0]["result"]["message_id"])
    wait(lambda: [c for c in sends() if "Eva Executive Brief" in c["body"]["text"]], 30, "brief after Run now")
    tg_press(btn, n[0]["result"]["message_id"])
    ans = wait(lambda: (lambda a: a if len(a) >= 2 else None)([x for x in tg_calls() if x["method"] == "answerCallbackQuery"]), 15, "second press")
    show("Run now presses", [a["body"]["text"] for a in ans])
    check("Telegram Run now runs it once; a second press says a newer run already started",
          "is running now" in ans[0]["body"]["text"] and "newer run already started" in ans[1]["body"]["text"] and len([c for c in sends() if "Eva Executive Brief" in c["body"]["text"]]) == 1)

    # 2c. Restart in the middle of a run -> interrupted, one notice, not re-run.
    print("    " + ctl("stop"), flush=True)
    write_cfg(timeout=900)
    start()
    omp(30)
    tg_reset()
    s, b = http("POST", "/api/routines/morning_brief/run")
    rid = b["run"]["id"]
    time.sleep(3)
    print("    " + ctl("kill9"), flush=True)
    omp(1)
    start()
    time.sleep(3)
    r = next(x for x in runs("morning_brief") if x["id"] == rid)
    act = http("GET", "/api/dots/routines/activity?thread_id=morning_brief")[1]
    n = notices()
    show("interrupted run", {k: r[k] for k in ("outcome", "reason", "notified_at")})
    show("routine turn", {k: act["activity"][k] for k in ("running", "outcome", "step")})
    check("restart mid-run: run interrupted, its turn closed as interrupted, ONE notice", r["outcome"] == "interrupted" and act["activity"]["outcome"] == "interrupted" and len(n) == 1, n[0]["body"]["text"] if n else "")
    print("    " + ctl("stop"), flush=True)
    start()
    time.sleep(3)
    check("another restart: no second notice, no automatic re-run", len(notices()) == 1 and not [x for x in runs("morning_brief") if x["outcome"] == "running"])

    # 2d. Late rule: due while down and within the window -> runs once at startup, says it ran late.
    print("    " + ctl("stop"), flush=True)
    now = datetime.datetime.now(datetime.timezone.utc)
    slot = (now - datetime.timedelta(minutes=2)).replace(second=0, microsecond=0)
    write_cfg(slot.hour, slot.minute, window=120)
    tg_reset()
    start()
    slot_s = slot.strftime("%Y-%m-%dT%H:%M:00Z")
    r = wait(lambda: next((x for x in runs("morning_brief") if x["scheduled_for"] == slot_s and x["outcome"] not in ("running",)), None), 40, "late run")
    late_msgs = [c for c in sends() if "Ran late" in c["body"]["text"]]
    show("late run", {k: r[k] for k in ("trigger", "scheduled_for", "late_by_secs", "outcome")})
    show("brief starts with", late_msgs[0]["body"]["text"].split("\n")[0] if late_msgs else None)
    check("due while down, within the window: ran once at startup (trigger late) and the brief says it ran late", r["trigger"] == "late" and r["outcome"] == "ok" and len(late_msgs) == 1)
    print("    " + ctl("stop"), flush=True)
    start()
    time.sleep(8)
    check("restart after the late run: that slot never runs twice", len([x for x in runs("morning_brief") if x["scheduled_for"] == slot_s]) == 1)
    # Missed: past the window -> recorded as missed + one notice, never run.
    print("    " + ctl("stop"), flush=True)
    # The minute after the late slot: after the routine was first seen (earlier slots are ignored by
    # design), and more than the 1-minute window ago.
    slot = datetime.datetime.strptime(slot_s, "%Y-%m-%dT%H:%M:00Z").replace(tzinfo=datetime.timezone.utc) + datetime.timedelta(minutes=1)
    while (datetime.datetime.now(datetime.timezone.utc) - slot).total_seconds() < 75:
        time.sleep(1)
    write_cfg(slot.hour, slot.minute, window=1)
    tg_reset()
    start()
    slot_m = slot.strftime("%Y-%m-%dT%H:%M:00Z")
    r = wait(lambda: next((x for x in runs("morning_brief") if x["scheduled_for"] == slot_m), None), 30, "missed record")
    time.sleep(3)
    n = notices()
    show("missed", {k: r[k] for k in ("outcome", "reason", "late_by_secs")})
    show("notice", n[0]["body"]["text"] if n else None)
    check("past the window: recorded as missed, one notice, the brief did not run", r["outcome"] == "missed" and len(n) == 1 and not [c for c in sends() if "Eva Executive Brief" in c["body"]["text"]])
    print("    " + ctl("stop"), flush=True)
    start()
    time.sleep(8)
    check("restart: the missed slot is not noticed or run again", len(notices()) == 1 and len([x for x in runs("morning_brief") if x["scheduled_for"] == slot_m]) == 1)

    # 2e. Workbench watcher: no-news polls are 'unchanged'; a failing streak gives ONE notice.
    rs = runs("workbench_watch", 5)
    show("watcher runs", [(x["outcome"], x["summary"]) for x in rs[:3]])
    check("watcher polls with nothing new are recorded as unchanged (no model involved)", any(x["outcome"] == "unchanged" for x in rs))
    tg_reset()
    stub_ctl(watch_fail=True)
    time.sleep(22)
    stub_ctl(watch_fail=False)
    time.sleep(7)
    failed = [x for x in runs("workbench_watch", 20) if x["outcome"] == "failed"]
    n = [c for c in sends() if "Workbench watcher didn't run" in c["body"]["text"]]
    show("failing streak", {"failed_runs": len(failed), "notices": len(n), "text": n[0]["body"]["text"] if n else None})
    check("a failing streak of the watcher gives exactly one notice", len(failed) >= 3 and len(n) == 1)
    s, v = http("GET", "/api/overview")
    show("overview routines[0]", {k: v["routines"][0][k] for k in ("id", "enabled", "schedule", "running", "next_due_at")})
    check("overview carries routines (additive)", [r["id"] for r in v["routines"]] == ["morning_brief", "adc_health_monitor", "workbench_watch"])


# -------------------------------------------------------------------------------------------------
def connectors():
    print("\n== 3. Connectors ==", flush=True)
    http("POST", "/_mode", {"name": "gleapish", "mode": "ok"}, base=MCP)
    http("POST", "/_mode", {"name": "auth", "mode": "401"}, base=MCP)
    time.sleep(8)
    s, v = http("GET", "/api/connectors")
    by = {c["id"]: c for c in v["connectors"]}
    for c in v["connectors"]:
        show(c["id"], {k: c[k] for k in ("state", "usable", "detail", "tool_count", "retry_after_secs", "next_check_at")})
    check("HTTP server with configured header: ok with tools listed", by["gleap"]["state"] == "ok" and by["gleap"]["tool_count"] == 3)
    sl = by["slack"]
    check("OAuth server (we hold no credentials) answering 401: never called sign-in-required by the probe; 'unknown' until use shows otherwise",
          sl["usable"] and sl["http_status"] == 401 and ((sl["state"] == "unknown" and "signs in through omp" in sl["detail"]) or (sl["state"] == "ok" and sl["checked_by"] == "use")), f"{sl['state']} / {sl['checked_by']} / {sl['detail']}")
    check("503 with Retry-After: unreachable, Retry-After honoured (next check +120 s)", by["context7"]["state"] == "unreachable" and by["context7"]["retry_after_secs"] == 120)
    check("closed port: unreachable 'connection refused'; slow server: 'no answer within 3 s'", "connection refused" in by["firecrawl"]["detail"] and "no answer within 3 s" in by["slowpoke"]["detail"])
    check("stdio: installed -> ok (never spawned); missing command -> unreachable; disabled -> disabled",
          by["gmail"]["state"] == "ok" and by["aws-mcp"]["state"] == "unreachable" and not by["aws-mcp"]["usable"] and by["gmail-hosted"]["state"] == "disabled")
    raw = json.dumps(v) + open(HOME + "/eva-d.log").read() + json.dumps(http("GET", "/api/overview")[1])
    log = http("GET", "/_log", base=MCP)[1]["requests"]
    check("header values never returned or logged", "TEST-SECRET-VALUE-123" not in raw and "x-test-key" not in raw.lower())
    check("the configured header goes only to its own server", all(r["has_test_key"] == (r["name"] == "gleapish") for r in log), str({(r["name"], r["has_test_key"]) for r in log}))
    # Health change ok -> sign_in_required: one notice, not one per probe; recovery one line.
    tg_reset()
    http("POST", "/_mode", {"name": "gleapish", "mode": "401"}, base=MCP)
    g = wait(lambda: (lambda c: c if c["state"] == "sign_in_required" else None)(next(c for c in http("GET", "/api/connectors")[1]["connectors"] if c["id"] == "gleap")), 70, "gleap sign-in required", every=2)
    show("gleap", {k: g[k] for k in ("state", "usable", "detail", "stale", "tool_count")})
    probes_before = len([r for r in http("GET", "/_log", base=MCP)[1]["requests"] if r["name"] == "gleapish" and r["method"] == "initialize"])
    wait(lambda: len([r for r in http("GET", "/_log", base=MCP)[1]["requests"] if r["name"] == "gleapish" and r["method"] == "initialize"]) > probes_before, 100, "another gleap probe", every=2)
    time.sleep(1)
    gn = [c for c in sends() if c["body"]["text"].startswith("Gleap needs you to sign in again")]
    show("notice", gn[0]["body"]["text"] if gn else None)
    check("ok -> sign_in_required raises ONE notice across repeated probes; cached tools kept (stale)", len(gn) == 1 and g["stale"] and g["tool_count"] == 3)
    # Use it: a parallel brief skips gleap with the sentence; slack refuses its sign-in in use.
    omp(1, "signin_slack")
    tg_reset()
    s, b = http("POST", "/api/dots/eva/chat", {"message": "check slack, gmail and gleap ECHOALL", "thread_id": "th-conn"})
    reply = b["reply"]["content"]
    act = http("GET", "/api/dots/eva/activity?thread_id=th-conn")[1]["activity"]
    show("activity recent", [r["label"] for r in act["recent"]])
    check("parallel lane skips Gleap with the plain sentence (activity step + synthesis input)",
          any(r["label"].startswith("Gleap needs you to sign in again on the server") for r in act["recent"]) and "### Gleap — NOT CHECKED: Gleap needs you to sign in again on the server" in reply)
    check("Slack's sign-in refusal seen in use is reported (section) and recorded (slack -> sign_in_required)",
          "Slack needs you to sign in again on the server" in reply and next(c for c in http("GET", "/api/connectors")[1]["connectors"] if c["id"] == "slack")["state"] == "sign_in_required")
    sn = [c for c in sends() if c["body"]["text"].startswith("Slack needs you to sign in again")]
    check("one notice for Slack's change too", len(sn) == 1, sn[0]["body"]["text"] if sn else "")
    s, b = http("POST", "/api/dots/eva/chat", {"message": "check slack, gmail and gleap ECHOALL", "thread_id": "th-conn2"})
    act = http("GET", "/api/dots/eva/activity?thread_id=th-conn2")[1]["activity"]
    check("next turn skips Slack too without spending a sub-agent", any(r["label"].startswith("Slack needs you to sign in again") for r in act["recent"]), str([r["label"] for r in act["recent"]]))
    tg_reset()
    http("POST", "/_mode", {"name": "gleapish", "mode": "ok"}, base=MCP)
    wait(lambda: next(c for c in http("GET", "/api/connectors")[1]["connectors"] if c["id"] == "gleap")["state"] == "ok", 100, "gleap ok again", every=2)
    time.sleep(1)
    check("recovery: one 'Gleap is working again.' line", [c["body"]["text"] for c in sends()] == ["Gleap is working again."], str([c["body"]["text"] for c in sends()]))
    omp(1, "ok")


if __name__ == "__main__":
    which = sys.argv[1:] or ["approvals", "routines", "connectors"]
    for name in which:
        globals()[name]()
    ok = sum(1 for _, c in RESULTS if c)
    print(f"\n{ok}/{len(RESULTS)} checks passed", flush=True)
    sys.exit(0 if ok == len(RESULTS) else 1)
