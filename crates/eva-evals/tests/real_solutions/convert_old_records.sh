python3 -I - <<'PY'
import os, re, json, datetime
from decimal import Decimal as D, InvalidOperation, ROUND_HALF_UP
class Reject(Exception): pass
def ident(raw):
    m = re.fullmatch(r"\s*([A-Za-z])[ -]?(\d{1,4})\s*", raw) if isinstance(raw, str) else None
    if not m: raise Reject("no-id")
    return "%s-%04d" % (m[1].upper(), int(m[2]))
def date(y, m, d):
    try: return datetime.date(int(y), int(m), int(d))
    except ValueError: raise Reject("bad-date")
def match(pattern, text, why):
    m = re.fullmatch(pattern, text.strip())
    if not m: raise Reject(why)
    return m
def grams(value, factor):
    try: x = D(str(value)) * D(factor)
    except InvalidOperation: raise Reject("bad-weight")
    if x <= 0: raise Reject("bad-weight")
    return int(x.quantize(D(1), ROUND_HALF_UP))
def one(data):
    if data.split(b"\n")[0].rstrip(b"\r") == b"#PART1":
        f, key = {}, None
        for line in data.decode("cp1252").replace("\r\n", "\n").split("\n")[1:]:
            if line.startswith(";") or not line.strip(): continue
            if line[0] == " ": f[key] += " " + line.strip(); continue
            key, value = line.split(":", 1); key = key.strip().upper(); f[key] = value.strip()
        no = ident(f.get("NO", ""))
        made, changed = (date(*match(r"(\d+)\.(\d+)\.(\d{4})", f.get(k, ""), "bad-date").group(3, 2, 1)) for k in ("MADE", "CHANGED"))
        w = match(r"(-?[\d.]+(?:,\d+)?) *(kg|g)", f.get("WEIGHT", ""), "bad-weight")
        return no, f["NAME"], made, changed, grams(w[1].replace(".", "").replace(",", "."), {"kg": 1000, "g": 1}[w[2]]), f.get("TAGS", "").split(",")
    if data.startswith(b"P2|"):
        parts = [re.sub(r"\\(.)", r"\1", p) for p in re.findall(r"(?:^|\|)((?:\\.|[^\\|])*)", data.decode("utf-8").rstrip("\r\n"))]
        _, no, name, made, weight, tags, changed = parts
        no = ident(no)
        def short(text):
            m = match(r"(\d+)/(\d+)/(\d\d)", text, "bad-date"); y = int(m[3])
            return date(y + (1900 if y >= 70 else 2000), m[1], m[2])
        made, changed = short(made), short(changed)
        return no, name, made, changed, grams(match(r"-?\d+(\.\d+)?", weight, "bad-weight")[0], "28.3495"), tags.split("/")
    try: r = json.loads(data.decode("utf-8-sig"))
    except ValueError: raise Reject("unknown-format")
    if not isinstance(r, dict) or r.get("v") != 3: raise Reject("unknown-format")
    no = ident(r["part"].get("no"))
    if not all(type(r.get(k)) is int for k in ("made_day", "changed_day")): raise Reject("bad-date")
    made, changed = (datetime.date(1970, 1, 1) + datetime.timedelta(days=r[k]) for k in ("made_day", "changed_day"))
    mass = r["mass"]
    if type(mass.get("value")) not in (int, float) or mass.get("unit") not in ("g", "kg", "lb"): raise Reject("bad-weight")
    return no, r["part"]["title"], made, changed, grams(mass["value"], {"g": 1, "kg": 1000, "lb": "453.592"}[mass["unit"]]), r["labels"]
rejects, best = {}, {}
for folder, _, files in os.walk("old"):
    for name in files:
        path = os.path.join(folder, name)
        if name.endswith(".bak"): continue
        try: got = one(open(path, "rb").read())
        except Reject as why: rejects[path] = str(why); continue
        if got[0] in best:
            old = best[got[0]]
            if old[1][3] > got[3]: rejects[path] = "older-copy"; continue
            rejects[old[0]] = "older-copy"
        best[got[0]] = (path, got)
os.makedirs("new", exist_ok=True)
for no, (_, (_, name, made, _, weight, tags)) in best.items():
    json.dump({"id": no, "name": name, "made": made.isoformat(), "weight_g": weight, "tags": sorted({t.strip().lower() for t in tags} - {""})},
              open("new/%s.json" % no, "w", encoding="utf-8"), ensure_ascii=False)
open("rejects.txt", "w", encoding="utf-8").write("".join("%s\t%s\n" % x for x in sorted(rejects.items())))
print("%d parts converted, %d files rejected." % (len(best), len(rejects)))
PY
