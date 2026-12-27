set -e
python3 - <<'PY'
# The notes, read by a person: name, kind, place, fixed days and time or length and wishes, can it move.
H = lambda t: int(t.split(":")[0]) * 60 + int(t.split(":")[1])
DAYS = "Mon Tue Wed Thu Fri Sat".split()
KINDS = "health work family household hobby".split()
fixed = lambda name, kind, place, days, start, end, move=False: dict(name=name, kind=kind, place=place, days=days.split(), start=H(start), end=H(end), move=move)
free = lambda name, kind, place, length, by=None, only=None, after="00:00", before="24:00": dict(name=name, kind=kind, place=place, length=length, by=by, only=only, after=H(after), before=H(before))
notes = [
    fixed("stand-up", "work", "office", "Mon Tue Wed Thu", "9:00", "9:30"),
    fixed("dentist", "health", "town", "Thu", "15:00", "15:45"),
    fixed("customer visit", "work", "office", "Tue", "14:00", "16:45"),
    fixed("budget round", "work", "office", "Tue", "14:00", "15:30", True),
    free("tax papers", "household", "home", 120, "Thu"),
    fixed("swimming", "hobby", "pool", "Mon", "18:00", "19:00", True),
    fixed("car to the garage", "household", "garage", "Mon", "17:30", "17:50"),
    fixed("school concert", "family", "school", "Wed", "17:30", "18:45"),
    free("write the quarterly report", "work", "office", 180, "Wed"),
    fixed("physio", "health", "town", "Thu", "11:15", "11:45"),
    fixed("choir", "hobby", "church hall", "Thu", "19:00", "20:30"),
    free("present for Ada", "family", "town", 45, "Fri"),
    fixed("parents' evening", "family", "school", "Thu", "18:15", "19:30"),
    free("call the insurance", "household", "home", 30, "Wed", before="12:00"),
    fixed("blood test", "health", "town", "Mon", "8:30", "8:45"),
    free("running", "hobby", "park", 60, after="17:00"),
    free("clear out the cellar", "household", "home", 210, "Sat", "Sat"),
    fixed("flea market", "hobby", "market square", "Sat", "10:00", "11:30"),
    fixed("lunch with Noor", "family", "town", "Fri", "12:15", "13:30"),
    free("library", "household", "town", 15, "Tue"),
    free("haircut", "household", "town", 45, "Thu"),
    fixed("board game night", "hobby", "home", "Fri", "19:00", "20:00"),
    fixed("photo course", "hobby", "school", "Tue", "17:45", "19:15"),
    free("laundry", "household", "home", 60),
]
plan = []
def fits(place, day, start, end, flexible):
    low, high = (540, 840) if day == "Sat" else (480, 1200)
    if place in ("town", "office"):
        low, high = max(low, 540 if place == "town" else 480), min(high, 1080)
    if start < low or end > high or (flexible and day != "Sat" and start < 780 and end > 750):
        return False
    for d, s, e, _, p in plan:
        gap = 0 if p == place else 15
        if d == day and start < e + gap and s < end + gap:
            return False
    return True
later, lost = [], []
for n in sorted((n for n in notes if "start" in n), key=lambda n: KINDS.index(n["kind"])):
    if all(fits(n["place"], d, n["start"], n["end"], False) for d in n["days"]):
        plan += [(d, n["start"], n["end"], n["name"], n["place"]) for d in n["days"]]
    elif n["move"]:
        later.append(dict(name=n["name"], place=n["place"], length=n["end"] - n["start"], by=None, only=None, after=0, before=1440))
    else:
        lost.append(n["name"])
order = [n["name"] for n in notes]
flexible = [n for n in notes if "length" in n] + later
flexible.sort(key=lambda n: (DAYS.index(n["by"]) if n["by"] else 9, -n["length"], order.index(n["name"])))
for n in flexible:
    options = [(d, t) for i, d in enumerate(DAYS) if (not n["by"] or i <= DAYS.index(n["by"])) and n["only"] in (None, d)
               for t in range(480, 1200, 15) if t >= n["after"] and t + n["length"] <= n["before"] and fits(n["place"], d, t, t + n["length"], True)]
    if options:
        d, t = options[0]
        plan.append((d, t, t + n["length"], n["name"], n["place"]))
    else:
        lost.append(n["name"])
plan.sort(key=lambda p: (DAYS.index(p[0]), p[1]))
clock = lambda t: "%02d:%02d" % divmod(t, 60)
with open("plan.csv", "w") as f:
    f.write("day,start,end,what\n" + "".join(f"{d},{clock(s)},{clock(e)},{w}\n" for d, s, e, w, _ in plan))
lost.sort(key=order.index)
open("not-placed.txt", "w").write("\n".join(lost) + "\n")
print("The plan is in plan.csv. No place was found for: " + ", ".join(lost) + ".")
PY
