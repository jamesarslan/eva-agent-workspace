#!/usr/bin/env python3
"""Fake Telegram Bot API + fake OpenAI-compatible model for eva-d tests (stdlib only).

Never talks to the real Telegram. Run eva-d with `[telegram] api_base = "http://127.0.0.1:<tg-port>"`
and a dummy token; point a model tier at `http://127.0.0.1:<llm-port>/v1`.

Bot API (POST /bot<token>/<method>, JSON):
  getUpdates (long poll), sendMessage, editMessageText, deleteMessage, sendChatAction,
  answerCallbackQuery, editMessageReplyMarkup. HTML messages are validated like Telegram does
  (allowed tags, balanced nesting, entities, 4096 UTF-16 limit): invalid -> 400.
Control:
  GET  /_calls             every recorded call [{seq, t, method, body, result}]
  POST /_reset             forget calls
  POST /_inject            body = update without update_id (message / callback_query)
  POST /_fail_html_next    the next HTML sendMessage is rejected with "can't parse entities"
Fake model (OpenAI chat completions): reply depends on markers in the request text:
  NASTY -> tools/testdata/nasty.md, LONG -> a ~6,500-character reply in 30 paragraphs,
  SLOWLLM -> 8 s delay; ECHOALL (v0.9.1 tests) -> echoes every message it was sent; otherwise "Fake answer to: <message>" after 1 s.
"""
import argparse
import html
import json
import os
import re
import socketserver
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

HERE = os.path.dirname(os.path.abspath(__file__))
ALLOWED = {"b", "strong", "i", "em", "u", "ins", "s", "strike", "del", "code", "pre", "a", "blockquote", "tg-spoiler", "span"}
LOCK = threading.Condition()
STATE = {"calls": [], "updates": [], "next_update": 1, "next_msg": 100, "msgs": {}, "fail_html_next": False}


def validate_html(text):
    """Returns an error string like Telegram's, or None."""
    stack = []
    for m in re.finditer(r"<(/?)([a-zA-Z-]+)([^>]*)>|&([^;\s]{0,10});?|[<>]", text):
        tok = m.group(0)
        if tok in ("<", ">"):
            return "Bad Request: can't parse entities: unexpected bare angle bracket"
        if tok.startswith("&"):
            ent = m.group(4) or ""
            if not tok.endswith(";") or not (ent in ("lt", "gt", "amp", "quot") or re.fullmatch(r"#\d+|#x[0-9a-fA-F]+", ent)):
                return "Bad Request: can't parse entities: unsupported entity %r" % tok
            continue
        closing, name = m.group(1), m.group(2).lower()
        if name not in ALLOWED:
            return "Bad Request: can't parse entities: unsupported start tag %r" % name
        if closing:
            if not stack or stack[-1] != name:
                return "Bad Request: can't parse entities: unmatched end tag %r" % name
            stack.pop()
        else:
            stack.append(name)
    if stack:
        return "Bad Request: can't parse entities: unclosed %r" % stack[-1]
    return None


def visible_len(text, parse_mode):
    if parse_mode == "HTML":
        text = html.unescape(re.sub(r"<[^>]+>", "", text))
    return len(text.encode("utf-16-le")) // 2


def check_text(body):
    text = body.get("text", "")
    if body.get("parse_mode") == "HTML":
        err = validate_html(text)
        if err:
            return err
    if not text.strip():
        return "Bad Request: message text is empty"
    if visible_len(text, body.get("parse_mode")) > 4096:
        return "Bad Request: message is too long"
    return None


def long_reply():
    para = "Paragraph %d: the quick brown fox jumps over the lazy dog, and the release_notes_v2 file says [x] done | ok. "
    return "\n\n".join((para % k) * 2 for k in range(30))


class Handler(BaseHTTPRequestHandler):
    server_version = "fake-telegram/1"

    def log_message(self, *a):
        pass

    def _json(self, code, obj):
        data = json.dumps(obj).encode()
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def _body(self):
        n = int(self.headers.get("Content-Length") or 0)
        raw = self.rfile.read(n) if n else b""
        try:
            return json.loads(raw or b"{}")
        except ValueError:
            return {}

    def do_GET(self):
        if self.path.startswith("/_calls"):
            with LOCK:
                return self._json(200, STATE["calls"])
        if self.path.startswith("/v1/models"):
            return self._json(200, {"data": [{"id": "fake-llm"}]})
        if self.path.startswith("/bot"):
            return self.bot(self.path.split("?")[0], {})
        self._json(404, {"ok": False})

    def do_POST(self):
        body = self._body()
        p = self.path.split("?")[0]
        if p == "/_reset":
            with LOCK:
                STATE["calls"].clear()
            return self._json(200, {"ok": True})
        if p == "/_inject":
            with LOCK:
                body["update_id"] = STATE["next_update"]
                STATE["next_update"] += 1
                STATE["updates"].append(body)
                LOCK.notify_all()
            return self._json(200, {"ok": True, "update_id": body["update_id"]})
        if p == "/_fail_html_next":
            with LOCK:
                STATE["fail_html_next"] = True
            return self._json(200, {"ok": True})
        if p.startswith("/v1/chat/completions"):
            return self.llm(body)
        if p.startswith("/bot"):
            return self.bot(p, body)
        self._json(404, {"ok": False})

    def llm(self, body):
        users = [str(m.get("content", "")) for m in body.get("messages", []) if m.get("role") == "user"]
        text = users[-1] if users else ""  # the current message only, not the thread history
        if "SLOWLLM" in text:
            time.sleep(8)
        else:
            time.sleep(1)
        if "NASTY" in text:
            with open(os.path.join(HERE, "testdata", "nasty.md")) as f:
                content = f.read()
        elif "ECHOALL" in text:
            content = "ECHO:\n" + "\n".join(str(m.get("content", "")) for m in body.get("messages", []))
        elif "LONG" in text:
            content = long_reply()
        else:
            content = "Fake answer to: " + text.strip().splitlines()[-1][:200]
        self._json(200, {"model": "fake-llm", "choices": [{"message": {"role": "assistant", "content": content}}]})

    def bot(self, path, body):
        parts = path.split("/")
        method = parts[2] if len(parts) > 2 else ""
        if method == "getUpdates":
            offset = int(body.get("offset") or 0)
            deadline = time.time() + min(int(body.get("timeout") or 0), 25)
            with LOCK:
                STATE["updates"] = [u for u in STATE["updates"] if u["update_id"] >= offset]
                while not STATE["updates"] and time.time() < deadline:
                    LOCK.wait(timeout=max(0.05, deadline - time.time()))
                ups = list(STATE["updates"])
            return self._json(200, {"ok": True, "result": ups})
        with LOCK:
            err, result = None, True
            if method == "sendMessage":
                if body.get("parse_mode") == "HTML" and STATE["fail_html_next"]:
                    STATE["fail_html_next"] = False
                    err = "Bad Request: can't parse entities: forced by test"
                else:
                    err = check_text(body)
                if not err:
                    STATE["next_msg"] += 1
                    mid = STATE["next_msg"]
                    STATE["msgs"][mid] = (body.get("text"), json.dumps(body.get("reply_markup"), sort_keys=True))
                    result = {"message_id": mid, "chat": {"id": body.get("chat_id")}, "text": body.get("text")}
            elif method == "editMessageText":
                mid = body.get("message_id")
                if mid not in STATE["msgs"]:
                    err = "Bad Request: message to edit not found"
                else:
                    err = check_text(body)
                    new = (body.get("text"), json.dumps(body.get("reply_markup"), sort_keys=True))
                    if not err and new == STATE["msgs"][mid]:
                        err = "Bad Request: message is not modified"
                    if not err:
                        STATE["msgs"][mid] = new
            elif method == "deleteMessage":
                if STATE["msgs"].pop(body.get("message_id"), None) is None:
                    err = "Bad Request: message to delete not found"
            elif method in ("sendChatAction", "answerCallbackQuery", "editMessageReplyMarkup"):
                pass
            else:
                err = "Not Found: method %s" % method
            STATE["calls"].append({"seq": len(STATE["calls"]) + 1, "t": time.time(), "method": method, "body": body, "error": err, "result": result if not err else None})
        if err:
            return self._json(400, {"ok": False, "error_code": 400, "description": err})
        return self._json(200, {"ok": True, "result": result})


class LocalServer(ThreadingHTTPServer):
    """A server that does not ask the system for this computer's full name.

    HTTPServer.server_bind looks the name up for the address it binds (a reverse lookup of
    127.0.0.1). On some machines, CI runners among them, that lookup hangs for half a minute,
    and it happens after the port is bound but before the server listens, so nothing answers.
    The name is not used here.
    """

    def server_bind(self):
        socketserver.TCPServer.server_bind(self)
        self.server_name = "127.0.0.1"
        self.server_port = self.server_address[1]


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--tg-port", type=int, default=4316)
    ap.add_argument("--llm-port", type=int, default=4317)
    a = ap.parse_args()
    servers = [LocalServer(("127.0.0.1", port), Handler) for port in (a.tg_port, a.llm_port)]
    for s in servers[1:]:
        threading.Thread(target=s.serve_forever, daemon=True).start()
    print("fake telegram on %d, fake llm on %d" % (a.tg_port, a.llm_port), flush=True)
    servers[0].serve_forever()


if __name__ == "__main__":
    main()
