set -e
python3 - <<'PY'
import collections, glob, gzip, re, zlib
shops, months = ["harbor", "north", "south"], ["2024-%02d" % m for m in range(1, 13)]
sales, expected = {s: {} for s in shops}, {}
def body(path):
    raw = open(path, "rb").read()
    if path.endswith(".gz"):
        raw = zlib.decompressobj(31).decompress(raw)
    return raw.decode()
# the newest export last, so that it wins
for path in sorted(glob.glob("exports/old/*.csv*")) + sorted(glob.glob("exports/resent/*.csv*")) + sorted(glob.glob("exports/*.csv*")):
    text = body(path)
    shop, month = re.match(r"# shop=(\w+) month=(\S+)", text).groups()
    end = re.search(r"^#end rows=(\d+)$", text, re.M)
    found = re.findall(r"^(\w-\d+);(\S{10});([\d.]+,\d\d);(ok|void|refund)$", text, re.M)
    if end and all(date.startswith(month) for _, date, _, _ in found):
        expected[month, shop] = int(end.group(1))
    for sale, date, amount, state in found:
        cents = int(re.sub(r"\D", "", amount))
        sales[shop][int(sale[2:])] = (date[:7], {"ok": cents, "void": 0, "refund": -cents}[state])
lines, years, empty = [], collections.Counter(), []
for month in months:
    for shop in shops:
        mine = [c for m, c in sales[shop].values() if m == month]
        total = sum(mine)
        if len(mine) != expected.get((month, shop), 0 if (month, shop) == ("2024-02", "north") else -1):
            empty.append(f"{month} {shop}")
            total = None
        lines.append((month, shop, total))
        years[shop] = None if total is None or years[shop] is None else years[shop] + total
lines += [("2024", s, years[s]) for s in shops]
with open("totals.csv", "w") as f:
    f.write("month,shop,total\n")
    for month, shop, total in lines:
        f.write("%s,%s,%s\n" % (month, shop, "" if total is None else "%d.%02d" % divmod(total, 100)))
print("Empty: " + ", ".join(empty) + ". The file for harbor 2024-07 holds the sales of June 2024 again, also in the older copy; "
      "the export for south 2024-09 lacks 11 sales that are in no copy. The year totals of these two shops are empty for the same reason.")
PY
