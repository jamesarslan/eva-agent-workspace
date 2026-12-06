#!/usr/bin/env python3
"""End-to-end Telegram checks for eva-d against tools/fake_telegram.py (stdlib only).

Expects: fake Telegram on --tg, eva-d (Telegram enabled, api_base = fake, dummy token, owner 111,
fake omp / fake wb / fake LLM) on --eva, and the fake wb log path. Prints one line per check and
exits non-zero on the first failure.
"""
import argparse
import json
import sys
import time
import urllib.request

OWNER, STRANGER, CHAT = 111, 999, 111


def http(url, body=None):
    data = None if body is None else json.dumps(body).encode()
    req = urllib.request.Request(url, data=data, headers={"Content-Type": "application/json"}, method="POST" if data is not None else "GET")
    with urllib.request.urlopen(req, timeout=40) as r:
        return json.loads(r.read() or b"null")


class T:
    def __init__(self, tg, eva, wb_log):
        self.tg, self.eva, self.wb_log = tg, eva, wb_log
        self.results = []

    def calls(self):
        return http(self.tg + "/_calls")

    def reset(self):
        http(self.tg + "/_reset", {})

    def msg(self, text, user=OWNER):
        http(self.tg + "/_inject", {"message": {"message_id": int(time.time() * 1000) % 10**9, "from": {"id": user}, "chat": {"id": CHAT, "type": "private"}, "text": text}})

    def press(self, data, message_id, user=OWNER):
        http(self.tg + "/_inject", {"callback_query": {"id": "cb%d" % int(time.time() * 1e6), "from": {"id": user}, "data": data, "message": {"message_id": message_id, "chat": {"id": CHAT}}}})

    def wait(self, pred, timeout=30, what="condition"):
        end = time.time() + timeout
        while time.time() < end:
            c = self.calls()
            r = pred(c)
            if r:
                return c, r
            time.sleep(0.3)
        raise AssertionError("timed out waiting for " + what + "\n" + json.dumps(self.calls()[-8:], indent=1)[:3000])

    def check(self, name, cond, detail=""):
        self.results.append((name, bool(cond), detail))
        print(("PASS " if cond else "FAIL ") + name + (" — " + detail if detail else ""), flush=True)
        if not cond:
            raise SystemExit(1)

    def wb_calls(self):
        try:
            return [l.strip() for l in open(self.wb_log) if l.split()[0] in ("approve", "reject")]
        except FileNotFoundError:
            return []


def sends(calls, ok=True):
    return [c for c in calls if c["method"] == "sendMessage" and (c["error"] is None) == ok]


def run(t):
    # 0. Sentinel push: the fake wb digest's two pending approvals arrive as cards with outcome-named buttons.
    c, cards = t.wait(lambda c: [x for x in sends(c) if x["body"].get("reply_markup", {}).get("inline_keyboard")] if len([x for x in sends(c) if x["body"].get("reply_markup")]) >= 2 else None, 40, "sentinel cards")
    labels = sorted(b["text"] for x in cards for row in x["body"]["reply_markup"]["inline_keyboard"] for b in row)
    t.check("sentinel pushes each new Workbench approval as a card with two outcome-named buttons",
            labels == ["Approve run run-abc123", "Approve run run-def456", "Reject run run-abc123", "Reject run run-def456"], str(labels))
    abc = next(x for x in cards if "run-abc123" in x["body"]["text"])
    deff = next(x for x in cards if "run-def456" in x["body"]["text"])
    t.check("card text escapes the reason and names the real effect",
            "&lt;staging&gt; &amp; deploy" in abc["body"]["text"] and "<code>wb approve run-abc123</code>" in abc["body"]["text"])
    abc_mid, def_mid = abc["result"]["message_id"], deff["result"]["message_id"]
    abc_yes = abc["body"]["reply_markup"]["inline_keyboard"][0][0]["callback_data"]
    card_id = abc_yes.split(":")[1]

    # 1. Unauthorized message and button press: ignored / refused, nothing runs.
    t.reset()
    t.msg("hello from a stranger", user=STRANGER)
    t.press(abc_yes, abc_mid, user=STRANGER)
    c, ans = t.wait(lambda c: [x for x in c if x["method"] == "answerCallbackQuery"], 15, "stranger callback answer")
    time.sleep(2)
    c = t.calls()
    t.check("stranger's message gets no reply and stranger's button press is refused",
            not sends(c) and ans[0]["body"]["text"] == "Not allowed." and not t.wb_calls())

    # 2. Approval: first press -> confirm step naming the command; nothing has run yet.
    t.reset()
    t.press(abc_yes, abc_mid)
    c, edits = t.wait(lambda c: [x for x in c if x["method"] == "editMessageText" and x["error"] is None], 15, "confirm view")
    kb = edits[-1]["body"]["reply_markup"]["inline_keyboard"][0]
    t.check("Approve opens a confirm step naming the exact command (no command run yet)",
            kb[0]["text"] == "Run: wb approve run-abc123" and kb[1]["text"] == "Back" and not t.wb_calls(), kb[0]["text"])
    confirm = kb[0]["callback_data"]
    # Confirm -> executes once, card edited to the result state without buttons.
    t.reset()
    t.press(confirm, abc_mid)
    c, edits = t.wait(lambda c: [x for x in c if x["method"] == "editMessageText" and "via Telegram" in x["body"]["text"]], 15, "decided view")
    t.check("Confirm runs `wb approve` exactly once and the card shows the result, buttons removed",
            t.wb_calls() == ["approve run-abc123"] and edits[-1]["body"]["reply_markup"] == {"inline_keyboard": []}
            and "Approved and executed via Telegram" in edits[-1]["body"]["text"], str(t.wb_calls()))
    # Double press of the confirm button and a stale press of the original Approve button.
    t.reset()
    t.press(confirm, abc_mid)
    t.press(abc_yes, abc_mid)
    c, answers = t.wait(lambda c: (lambda a: a if len(a) >= 2 else None)([x for x in c if x["method"] == "answerCallbackQuery"]), 15, "stale answers")
    t.check("double press and stale card say 'Already … nothing was done' and never act twice",
            all(a["body"]["text"].startswith("Already approved and executed") and "nothing was done" in a["body"]["text"] for a in answers)
            and t.wb_calls() == ["approve run-abc123"], " | ".join(a["body"]["text"] for a in answers))

    # 3. Reject needs the confirm step too; an expired confirm does nothing; Back restores the card.
    def_no = deff["body"]["reply_markup"]["inline_keyboard"][0][1]["callback_data"]
    t.reset()
    t.press(def_no, def_mid)
    c, edits = t.wait(lambda c: [x for x in c if x["method"] == "editMessageText"], 15, "reject confirm")
    kb = edits[-1]["body"]["reply_markup"]["inline_keyboard"][0]
    t.check("Reject also asks to confirm, naming `wb reject`", kb[0]["text"] == "Run: wb reject run-def456" and t.wb_calls() == ["approve run-abc123"])
    stale_minute = int(time.time() // 60) - 20
    t.reset()
    t.press("ap:%s:cn%d" % (def_no.split(":")[1], stale_minute), def_mid)
    c, answers = t.wait(lambda c: [x for x in c if x["method"] == "answerCallbackQuery"], 15, "expired answer")
    t.check("an expired confirm button does nothing", "expired" in answers[0]["body"]["text"] and t.wb_calls() == ["approve run-abc123"], answers[0]["body"]["text"])

    # 4. /inbox lists the remaining pending card with its buttons; /approve <id> shows the confirm step.
    t.reset()
    t.msg("/inbox")
    c, s = t.wait(lambda c: (lambda m: m if len(m) >= 2 else None)(sends(c)), 15, "/inbox")
    t.check("/inbox sends a header and each pending card with buttons",
            "1 pending approval" in s[0]["body"]["text"] and s[1]["body"]["reply_markup"]["inline_keyboard"][0][0]["text"] == "Approve run run-def456")
    t.reset()
    t.msg("/approve " + def_no.split(":")[1][:8])
    c, s = t.wait(lambda c: sends(c), 15, "/approve confirm")
    t.check("/approve <id> on a Workbench card shows the confirm step instead of running",
            s[0]["body"]["reply_markup"]["inline_keyboard"][0][0]["text"] == "Run: wb approve run-def456" and t.wb_calls() == ["approve run-abc123"])

    # 5. A live-tools turn: typing, ONE progress message edited in place (>= 3 s apart), then the answer, then the progress message is deleted.
    t.reset()
    t0 = time.time()
    t.msg("check slack and gmail NASTY")
    time.sleep(3)
    running = http(t.eva + "/api/dots/eva/activity?thread_id=")
    c, _ = t.wait(lambda c: [x for x in c if x["method"] == "deleteMessage"], 60, "turn to finish")
    took = time.time() - t0
    ok_sends = sends(c)
    progress = ok_sends[0]
    pid = progress["result"]["message_id"]
    edits = [x for x in c if x["method"] == "editMessageText" and x["body"].get("message_id") == pid]
    gaps = [round(b["t"] - a["t"], 2) for a, b in zip([progress] + edits, edits)]
    finals = ok_sends[1:]
    t.check("activity endpoint reports the Telegram turn as running mid-turn",
            running["running"] is True and running["activity"]["state"] in ("tool", "model"), json.dumps(running["activity"])[:300])
    t.check("typing indicator sent while the turn runs", any(x["method"] == "sendChatAction" and x["body"]["action"] == "typing" for x in c))
    t.check("one progress message, then edited in place",
            progress["body"]["text"].startswith("<i>") and len(edits) >= 1 and "reply_markup" not in progress["body"],
            "%d edits, gaps %s" % (len(edits), gaps))
    t.check("edits are rate-limited (>= ~3 s apart)", all(g >= 2.9 for g in gaps), str(gaps))
    texts = [progress["body"]["text"]] + [e["body"]["text"] for e in edits]
    t.check("progress shows the live line and finished steps", any("Checking Slack and Gmail" in x for x in texts) and any("✓ Checked Slack" in x for x in texts), " || ".join(texts)[:600])
    t.check("no burst of interim messages: exactly one answer message after the progress message",
            len(finals) == 1 and finals[0]["body"].get("parse_mode") == "HTML", "%d sends" % len(ok_sends))
    deleted = [x for x in c if x["method"] == "deleteMessage"]
    t.check("progress message deleted after the answer was sent", deleted[0]["body"]["message_id"] == pid and deleted[0]["seq"] > finals[-1]["seq"])
    h = finals[0]["body"]["text"]
    t.check("nasty Markdown arrives as valid Telegram HTML (accepted by the strict fake)",
            "snake_case_var" in h and "<b>Release check — v0.9.0</b>" in h and "<b>API_gateway</b>\n• Status: <i>degraded</i>\n• Owner: Sam" in h
            and "<pre><code class=\"language-rust\">" in h and "x &lt; y &amp;&amp; y &gt; z" in h and "[1]" in h, h[:200])
    print("    turn took %.1fs, %d edits, gaps %s" % (took, len(edits), gaps))

    # 6. A 6,000+ character reply is split on paragraph boundaries under 4,096.
    t.reset()
    t.msg("tell me a LONG story")
    c, _ = t.wait(lambda c: (lambda m: m if m and all("Paragraph 29" not in x["body"]["text"] for x in m[:-1]) and "Paragraph 29" in m[-1]["body"]["text"] else None)(sends(c)), 40, "long reply")
    c = t.calls()
    answer = [x for x in sends(c) if x["body"]["text"].startswith("Paragraph")]
    sizes = [len(x["body"]["text"]) for x in answer]
    t.check("6,000+ char reply split into several messages, each under 4,096, each starting at a paragraph",
            len(answer) >= 2 and sum(sizes) > 6000 and all(s < 4096 for s in sizes), str(sizes))

    # 7. Telegram rejects the HTML -> the same chunk is resent as plain text.
    t.reset()
    http(t.tg + "/_fail_html_next", {})
    t.msg("/help")
    c, s = t.wait(lambda c: sends(c), 15, "/help fallback")
    rejected = sends(c, ok=False)
    t.check("rejected HTML falls back to plain text", len(rejected) == 1 and "parse_mode" not in s[0]["body"] and "**Eva**" in s[0]["body"]["text"])

    # 8. Busy + /stop: a second message is told to wait; /stop cancels the live tool check.
    t.reset()
    t.msg("check slack SLOWOMP")
    time.sleep(4)
    t.msg("and another thing")
    c, s = t.wait(lambda c: [x for x in sends(c) if "Still on your last message" in x["body"]["text"]], 15, "busy reply")
    t.check("a message during a running turn is told to wait (no second turn starts)", "/stop" in s[0]["body"]["text"], s[0]["body"]["text"][:160])
    t.msg("/status")
    c, s = t.wait(lambda c: [x for x in sends(c) if "<b>Now:</b>" in x["body"]["text"]], 30, "/status")
    t.check("/status shows what is running now", "Checking Slack" in s[0]["body"]["text"] and "/stop" in s[0]["body"]["text"], s[0]["body"]["text"][:200])
    ts = time.time()
    t.msg("/stop")
    c, s = t.wait(lambda c: [x for x in sends(c) if "Stopped — nothing was saved." in x["body"]["text"]], 20, "stopped reply")
    t.check("/stop cancels the running turn promptly", time.time() - ts < 10, "%.1fs" % (time.time() - ts))
    act = http(t.eva + "/api/dots/eva/activity?thread_id=")
    t.check("activity reports the stopped turn as finished (outcome stopped)", act["running"] is False and act["activity"]["outcome"] == "stopped")
    t.reset()
    t.msg("/stop")
    c, s = t.wait(lambda c: sends(c), 15, "idle stop")
    t.check("/stop when idle says nothing is running", "Nothing is running." in s[0]["body"]["text"])
    print("ALL %d CHECKS PASSED" % len(t.results))


if __name__ == "__main__":
    ap = argparse.ArgumentParser()
    ap.add_argument("--tg", default="http://127.0.0.1:4316")
    ap.add_argument("--eva", default="http://127.0.0.1:4319")
    ap.add_argument("--wb-log", required=True)
    a = ap.parse_args()
    run(T(a.tg, a.eva, a.wb_log))
