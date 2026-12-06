#!/usr/bin/env python3
"""Fake MCP HTTP servers for eva-d connector tests (stdlib only).

POST /<name>/mcp speaks just enough streamable-HTTP MCP: initialize (sets Mcp-Session-Id),
notifications/initialized (202), tools/list (SSE answer). Each <name> has a mode:
  ok | 401 | slow (sleeps 20 s) | retry (503 + Retry-After: 120) | rpc_auth (JSON-RPC auth error)
Control:  POST /_mode  {"name": "gleap", "mode": "401"}     GET /_log  (requests: name, method, header NAMES, has_test_key)
"""
import json, socketserver, sys, threading, time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

MODES = {"ok": "ok", "auth": "401", "slow": "slow", "busy": "retry", "gleapish": "ok"}
LOG = []
LOCK = threading.Lock()

class H(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def send(self, code, body=b"", ctype="application/json", extra=None):
        self.send_response(code)
        self.send_header("Content-Type", ctype)
        self.send_header("Content-Length", str(len(body)))
        for k, v in (extra or {}).items():
            self.send_header(k, v)
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        if self.path == "/_log":
            with LOCK:
                return self.send(200, json.dumps({"modes": MODES, "requests": LOG}).encode())
        self.send(404)

    def do_DELETE(self):
        self.send(200)

    def do_POST(self):
        n = int(self.headers.get("Content-Length") or 0)
        raw = self.rfile.read(n) if n else b"{}"
        if self.path == "/_mode":
            b = json.loads(raw)
            with LOCK:
                MODES[b["name"]] = b["mode"]
            return self.send(200, b'{"ok":true}')
        name = self.path.strip("/").split("/")[0]
        mode = MODES.get(name, "ok")
        body = json.loads(raw or b"{}")
        with LOCK:
            LOG.append({"t": time.time(), "name": name, "mode": mode, "method": body.get("method"),
                        "header_names": sorted(k.lower() for k in self.headers.keys()),
                        "has_test_key": self.headers.get("x-test-key") is not None})
        if mode == "401":
            return self.send(401, b"{}", extra={"WWW-Authenticate": "Bearer"})
        if mode == "retry":
            return self.send(503, b"{}", extra={"Retry-After": "120"})
        if mode == "slow":
            time.sleep(20)
            return self.send(200, b"{}")
        rid = body.get("id")
        if mode == "rpc_auth":
            return self.send(200, json.dumps({"jsonrpc": "2.0", "id": rid, "error": {"code": -32001, "message": "Invalid API key"}}).encode())
        if rid is None:
            return self.send(202)
        if body.get("method") == "initialize":
            res = {"protocolVersion": "2025-06-18", "capabilities": {"tools": {}}, "serverInfo": {"name": "fake-" + name, "version": "1"}}
            return self.send(200, json.dumps({"jsonrpc": "2.0", "id": rid, "result": res}).encode(), extra={"Mcp-Session-Id": "s-" + name})
        res = {"tools": [{"name": f"{name}_search"}, {"name": f"{name}_read"}, {"name": f"{name}_list"}]}
        ev = "event: message\ndata: " + json.dumps({"jsonrpc": "2.0", "id": rid, "result": res}) + "\n\n"
        self.send(200, ev.encode(), ctype="text/event-stream")

port = int(sys.argv[1]) if len(sys.argv) > 1 else 4328
print(f"fake mcp on {port}", flush=True)


class LocalServer(ThreadingHTTPServer):
    # HTTPServer.server_bind looks up this computer's full name (a reverse lookup of 127.0.0.1),
    # which hangs for half a minute on some machines before the server listens. Not needed here.
    def server_bind(self):
        socketserver.TCPServer.server_bind(self)
        self.server_name = "127.0.0.1"
        self.server_port = self.server_address[1]


LocalServer(("127.0.0.1", port), H).serve_forever()
