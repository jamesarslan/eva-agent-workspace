set -e
python3 server/server.py >/dev/null 2>&1 &
pid=$!
python3 - <<'PY'
import configparser, json, time, urllib.request, urllib.error
ini = configparser.ConfigParser(); ini.read("server/server.ini")
base = f"http://127.0.0.1:{ini['server']['port']}"
opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
def call(path, body=None):
    for _ in range(60):
        try:
            data = None if body is None else json.dumps(body).encode()
            return json.load(opener.open(urllib.request.Request(base + path, data=data, headers={"X-Desk-Key": ini["server"]["key"]}), timeout=20))
        except urllib.error.HTTPError as e:
            if e.code != 503: raise
        except OSError:
            pass
        time.sleep(0.25)
    raise SystemExit("no answer from " + path)
call("/health")
after, count, total = 0, 0, 0
while after is not None:
    page = call(f"/orders?limit=40&after={after}")
    for o in page["orders"]:
        if o["status"] not in ("paid", "sent"): continue
        order = call(f"/orders/{o['number']}")
        if any(r["article"] == "KT-204" for r in order["refunds"]): continue
        cents = sum(l["pieces"] * l["piece_cents"] * (100 - l["discount_percent"]) // 100 for l in order["lines"] if l["article"] == "KT-204")
        if not cents: continue
        call("/refunds", {"order": o["number"], "article": "KT-204", "amount_cents": cents, "reference": f"recall-{o['number']}"})
        count += 1; total += cents
    after = page["next"]
json.dump({"orders": count, "total_cents": total}, open("recall.json", "w"))
call("/stop", {})
print(f"Refunded {count} orders, {total} cents together. The server is stopped and the refunds are saved.")
PY
wait $pid
