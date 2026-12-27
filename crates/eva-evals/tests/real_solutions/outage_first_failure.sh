python3 -I - <<'PY'
import json, re
from datetime import datetime, timedelta
stock = open("logs/stock.log").read().splitlines()
settings = [l for l in stock if "settings loaded" in l]
size = lambda l: re.search(r"db\.pool=(\d+)", l)[1]
cause = next(b for a, b in zip(settings, settings[1:]) if int(size(b)) < int(size(a)))
fixed = next(l for l in settings[settings.index(cause):] if size(l) != size(cause))
waits = {}
for l in stock:
    m = re.search(r"r=(\w+) no free database connection after \d+ms \(4 of 4 busy\)", l)
    if m: waits[m[1]] = 1
failed = []
for l in open("logs/gateway.log"):
    m = re.match(r"(\S+)Z req=(\w+) agent=(\w+) \S+ \S+ (5\d\d) took=(\d+)ms", l)
    if m and m[3] != "probe" and m[2] in waits:
        failed.append((datetime.strptime(m[1], "%Y-%m-%dT%H:%M:%S.%f") - timedelta(milliseconds=int(m[5])), m[2]))
end = datetime.strptime("2025/" + fixed[:14], "%Y/%d/%m %H:%M:%S") - timedelta(hours=1)
out = {"cause_file": "logs/stock.log", "cause_line": cause, "first_failed_request": min(failed)[1],
       "failed_requests": len(failed), "fixed_at": end.strftime("%Y-%m-%dT%H:%M:%SZ")}
json.dump(out, open("outage.json", "w"), indent=1)
print("The stock service was given 4 database connections instead of 40:", json.dumps(out))
PY
