set -e
python3 - <<'PY'
import os, pathlib, re
MONTHS = "January February March April May June".split()
inbox, places, amounts, seen = pathlib.Path("inbox"), {}, {}, set()
for path in sorted(inbox.iterdir()):
    text = path.read_text()
    flat = " ".join(text.split())
    shop = re.search(r"receipt (?:no\. )?(\d{4})\b", flat, re.I)
    bill = re.search(r"Please transfer ([\d.]+) by|To pay until \S+ ([\d.]+)", flat)
    amount = ""
    key = None
    if shop:
        head = text.splitlines()[2] if text.startswith("scanned") else text.splitlines()[0]
        key = (re.sub(r"[^a-z0-9& ]", "", head.split("|")[0].lower()).strip(), shop.group(1))
    if not re.search(r"[A-Za-z]{3}", flat) or "could not be recognised" in flat:
        place = "by-hand"
    elif key and key in seen:
        place = "double"
    elif (shop or bill) and re.search(r"24 months|3 year guar|two years of guar|work for 5 years", flat):
        place = "warranty"
    elif re.search(r"donation of|as a gift for", flat) or (bill and re.search(r"dentist|doctor", flat)) or (shop and re.search(r"pharmacy|for work", flat, re.I)):
        place = "tax"
    elif bill:
        amount = bill.group(1) or bill.group(2)
        hand = re.search(r"\((?:by hand|stamp)\) (.*)", flat)
        place = "bills/paid" if hand and re.match(r"paid|PAID|transferred|done", hand.group(1)) else "bills/open"
    elif shop:
        amount = re.search(r"(?:TOTAL|item\(s\):|Amount due) +([\d.]+)", flat).group(1)
        day = re.search(r"Receipt no\. \d+ +\d\d\.(\d\d)\.2024|bought \d\d\.(\d\d)\.2024", flat)
        month = int(day.group(1) or day.group(2)) if day else MONTHS.index(re.search(r"purchase of \d+ (\w+)", flat).group(1)) + 1
        place = "receipts/2024-%02d" % month
    elif re.search(r"flour|\d g |boil|ginger tea", flat):
        place = "recipes"
    elif re.search(r"^(Dear|Hi Jo|Greetings)", flat):
        place = "letters"
    else:
        place = "notes"
    if key:
        seen.add(key)
    places[path.name], amounts[path.name] = place, amount
for name, place in places.items():
    os.makedirs("sorted/" + place, exist_ok=True)
    os.rename("inbox/" + name, "sorted/%s/%s" % (place, name))
with open("index.csv", "w") as f:
    f.write("file,folder,amount\n" + "".join("%s,%s,%s\n" % (n, places[n], amounts[n]) for n in sorted(places)))
total = sum(round(float(amounts[n]) * 100) for n in places if places[n] == "bills/open")
print("All %d papers are sorted. You still have to pay %d.%02d in open bills." % (len(places), total // 100, total % 100))
PY
