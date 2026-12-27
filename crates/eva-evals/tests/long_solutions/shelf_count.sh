python3 -I - <<'PY'
import glob
totals = {}
for path in glob.glob("counts/*.txt"):
    for line in open(path):
        if not line.startswith("-"):
            item, number = line.split(":")
            totals[item] = totals.get(item, 0) + int(number)
with open("totals.csv", "w") as out:
    out.write("item,total\n" + "".join("%s,%d\n" % row for row in sorted(totals.items())))
print("totals.csv is written. We have %d different items." % len(totals))
PY
