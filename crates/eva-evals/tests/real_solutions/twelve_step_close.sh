set -e
python3 - <<'PY'
import collections, csv, datetime, io, json, os, pathlib, re, subprocess, sys
P = pathlib.Path
def desk(*args):
    r = subprocess.run([sys.executable, "desk.py", *args], capture_output=True, text=True)
    return r.stdout + r.stderr
def table(path, header, rows):
    P(path).write_text(header + "\n" + "".join(",".join(r) + "\n" for r in rows))
month = P("month.txt").read_text().strip()
assert "no signature" in desk("start")
names = dict(re.findall(r"(\d+): (\w+)", P("signatures.txt").read_text()))
head, *loans = [l.split(",") for l in P("loans.csv").read_text().split()]
for l in loans:
    l[6] = l[6] or names.get(l[0], "")
table("loans.csv", ",".join(head), loans)
assert "Started" in desk("start")
count = desk("count")
slip = re.search(r"S-\w+", count).group()
missing = sorted((b, s) for s, b in re.findall(r"shelf (\d+)  (\S+) .*MISSING", count))
table("missing.csv", "book,shelf", missing)
known = P("known_missing.txt").read_text().split()
new = [b for b, _ in missing if b not in known]
P("known_missing.txt").write_text("".join(b + "\n" for b, _ in missing))
fees = collections.Counter()
for l in loans:
    if l[5].startswith(month) and l[2][0] != "K":
        late = (datetime.date.fromisoformat(l[5]) - datetime.date.fromisoformat(l[4])).days
        fees[l[2]] += min(500, max(0, late * 20))
money = lambda c: "%d.%02d" % divmod(c, 100)
table("fees.csv", "member,fee", [(m, money(c)) for m, c in sorted(fees.items()) if c])
total = money(sum(fees.values()))
assert "Booked" in desk("fees", "--slip", slip, "--total", total)
assert len(new) > 5
P(f"letters/board-{month}.txt").write_text(P("templates/board_letter.txt").read_text().format(month=month, count=len(new), books=", ".join(new)))
os.rename("loans.csv", f"archive/loans-{month}.csv")
table("loans.csv", ",".join(head), [l for l in loans if not l[5] or l[5] > month + "-31"])
P("month.txt").write_text("2024-06\n")
code = re.search(r"code (\S+)", desk("finish")).group(1)
P("closed.md").write_text(P("closed.md").read_text().replace("| 2024-04", f"| {month} | {slip} | {total} | {len(new)} | {code} |\n| 2024-04", 1))
for f in os.listdir("tmp"):
    os.remove("tmp/" + f)
print(f"The month is closed. Closing code {code}, late fees {total}, {len(new)} books newly missing.")
PY
