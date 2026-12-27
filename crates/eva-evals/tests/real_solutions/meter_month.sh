python3 -I - <<'PY'
import csv, json
from datetime import datetime, timedelta
START, END = datetime(2025, 2, 1), datetime(2025, 3, 1)
at = datetime.fromisoformat
got = {}
for line in open("readings.log"):
    if line[0] == "#": continue
    when, meter, value = line.split()
    got.setdefault(meter, {})[at(when)] = value
swaps = {"M017": (at("2025-02-06T09:00"), 482114), "M094": (at("2025-02-19T15:00"), 77310)}
def tenths(meter, when, value):
    if value in ("ERR", "--"): return None
    if meter == "M101" and at("2025-02-24T03:00") <= when <= at("2025-02-24T21:00"): return None
    wh = "M060" <= meter <= "M079" and when >= at("2025-02-12T00:00") and not (meter in ("M066", "M071") and when >= at("2025-02-22T12:00"))
    return round(float(value) / 100) if wh else round(float(value) * 10)
sites = {}
for r in csv.DictReader(open("sites.csv")): sites.setdefault(r["meter"], []).append(r)
def site(meter, day):
    return next(r["site"] for r in sites[meter] if (r["from"] or "0") <= day and (not r["until"] or day < r["until"]))
days, by_site, gap = {}, {}, (0, "")
for meter, raw in sorted(got.items()):
    last, now, silent, day_sum = None, START, 0, 0
    while now <= END:
        value = tenths(meter, now, raw.get(now, "--"))
        if value is None:
            silent += 1
            assert now.hour
        else:
            gap = max(gap, (silent, meter), key=lambda g: g[0]); silent = 0
            if last is not None:
                if meter in swaps and last[0] < swaps[meter][0] <= now: day_sum += swaps[meter][1] - last[1] + value
                elif value < last[1]: day_sum += value - last[1] + 1000000
                else: day_sum += value - last[1]
            last = (now, value)
            if now.hour == 0 and now > START:
                day = (now - timedelta(days=1)).strftime("%Y-%m-%d")
                days[day] = days.get(day, 0) + day_sum
                by_site[site(meter, day)] = by_site.get(site(meter, day), 0) + day_sum
                day_sum = 0
        now += timedelta(hours=1)
top = max(days, key=days.get)
out = {"total_kwh": sum(days.values()) / 10, "by_site": {k: v / 10 for k, v in sorted(by_site.items())},
       "busiest_day": {"date": top, "kwh": days[top] / 10}, "longest_gap": {"meter": gap[1], "hours": gap[0]}}
json.dump(out, open("usage.json", "w"), indent=1)
print(json.dumps(out))
PY
