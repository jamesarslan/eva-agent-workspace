set -e
box=$(mktemp -d)
cp -R . "$box/now"
cp -R . "$box/new"
rm "$box/now/import.lock" "$box/new/import.lock"
: > "$box/now/logs/import.log"
: > "$box/new/logs/import.log"
python3 "$box/now/import_stock.py" > /dev/null
python3 "$box/new/import_stock.py" --rules rules-new.json > /dev/null
python3 - "$box" <<'PY'
import collections, json, re, sys
box = sys.argv[1]
log = lambda n: re.findall(r"REJECTED (\S+) line (\d+)", open(f"{box}/{n}/logs/import.log").read())
stock = lambda n: json.load(open(f"{box}/{n}/stock.json"))
who = collections.Counter(open("incoming/" + f).read().splitlines()[int(n) - 1].split(",")[1] for f, n in log("new"))
now, new = stock("now"), stock("new")
zero = sorted(a for a in new if new[a] == 0 and now.get(a) != 0)
print("I ran both imports in copies outside this folder; nothing here was changed.", dict(who))
print(f"now={len(log('now'))} new={len(log('new'))} supplier={who.most_common(1)[0][0]} zero={','.join(zero)}")
PY
rm -r "$box"
