set -e
T=$(mktemp -d)
all() { for n in $(python3 -c 'import json; print(*[o["number"] for o in json.load(open("data/orders.json"))])'); do python3 -B -m billing show data/orders.json "$n" > "$1/$n"; done; }
mkdir "$T/before" "$T/after"
all "$T/before"
python3 - <<'PY'
p = "billing/money.py"
s = open(p).read()
s = s.replace("    return (amount * rate + 50) // 100", "    if amount < 0:\n        return -percent(-amount, rate)\n    return (amount * rate + 50) // 100")
s = s.replace("def split(amount, weights):\n", "def split(amount, weights):\n    if amount < 0:\n        return [-part for part in split(-amount, weights)]\n")
s = s.replace('    return "%d.%02d" % (int(cents / 100), abs(cents) % 100)', '    return "%s%d.%02d" % ("-" if cents < 0 else "", abs(cents) // 100, abs(cents) % 100)')
open(p, "w").write(s)
PY
all "$T/after"
for f in "$T"/before/*; do n=${f##*/}; cmp -s "$f" "$T/after/$n" || echo "$n"; done | sort -n > resend.txt
rm -rf "$T"
echo "Fixed money.py: negative amounts are now split, rounded and printed as the mirror of positive ones. resend.txt lists $(wc -l < resend.txt | tr -d ' ') documents."
