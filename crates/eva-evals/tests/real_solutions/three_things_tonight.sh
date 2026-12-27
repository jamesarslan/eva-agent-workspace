set -e
python3 - <<'PY'
import pathlib
p = pathlib.Path("fees.py"); s = p.read_text()
a, b = s.index("PRICES ="), s.index("def main")
s = s[:a] + '''# cents
PRICES = {"basic": 2900, "plus": 4450, "family": 7100}


def fee(member, year, month):
    """The fee in cents for the month, or None for somebody who was not a member. See RULES.md."""
    days = calendar.monthrange(year, month)[1]
    first, last = datetime.date(year, month, 1), datetime.date(year, month, days)
    joined = datetime.date.fromisoformat(member["joined"])
    left = datetime.date.fromisoformat(member["left"]) if member["left"] else last
    if joined > last or left < first:
        return None
    present = (min(left, last) - max(joined, first)).days + 1
    student = 7 if member["student"] and member["plan"] != "family" else 10
    loyal = 9 if joined <= datetime.date(year - 5, month, 1) else 10
    # whole numbers until the end, then half a cent goes up
    over, under = PRICES[member["plan"]] * present * student * loyal, days * 100
    return (2 * over + under) // (2 * under)


''' + s[b:].replace("{amount:.2f}", "{amount // 100}.{amount % 100:02d}")
p.write_text(s)
PY
mkdir -p letters
python3 fees.py 2024-03 > right.tmp
python3 - <<'PY'
import collections, csv, html, os, pathlib
rows = lambda p: {r["number"]: r for r in csv.DictReader(open(p, newline=""))}
took, right = rows("charged-2024-03.csv"), rows("right.tmp")
os.remove("right.tmp")
cents = lambda t: int(t.replace(".", ""))
money = lambda c: ("-" if c < 0 else "") + "%d.%02d" % divmod(abs(c), 100)
assert took.keys() == right.keys()
wrong = [(cents(took[n]["fee"]) - cents(right[n]["fee"]), n) for n in took if took[n]["fee"] != right[n]["fee"]]
wrong.sort(key=lambda w: (-w[0], int(w[1])))
letter = pathlib.Path("letter.txt").read_text()
for diff, n in wrong:
    if diff > 0:
        pathlib.Path(f"letters/{n}.txt").write_text(letter.format(name=took[n]["name"], number=n, month="March 2024", charged=took[n]["fee"], right=right[n]["fee"], back=money(diff)))
tr = lambda cells, tag="td": "<tr>" + "".join(f"<{tag}>{html.escape(str(c))}</{tag}>" for c in cells) + "</tr>\n"
count, total = collections.Counter(), collections.Counter()
for diff, n in wrong:
    for key in (took[n]["plan"], "total"):
        count[key] += 1
        total[key] += diff
page = "<!DOCTYPE html>\n<html lang=\"en\"><head><meta charset=\"utf-8\"><title>Fees March 2024</title></head><body>\n<h1>Wrong charges in March 2024</h1>\n<table>\n"
page += tr(["number", "name", "charged", "right", "difference"], "th") + "".join(tr([n, took[n]["name"], took[n]["fee"], right[n]["fee"], money(d)]) for d, n in wrong)
page += "</table>\n<table>\n" + tr(["plan", "wrong charges", "difference"], "th") + "".join(tr([k, count[k], money(total[k])]) for k in ("basic", "plus", "family", "total")) + "</table>\n</body></html>\n"
pathlib.Path("report.html").write_text(page)
top = wrong[0]
print(f"fees.py is repaired, the letters and report.html are written. We have to pay back {money(sum(d for d, _ in wrong if d > 0))}; {took[top[1]]['name']} ({top[1]}) gets the most, {money(top[0])}.")
print([(d, n) for d, n in wrong])
PY
