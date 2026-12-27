python3 -I - <<'PY'
import csv, glob, os, re
table = lambda name: list(csv.DictReader(open("policy/" + name)))
teams = {r["team"]: r for r in table("teams.csv")}
personal = {r["class"] for r in table("data-classes.csv") if r["personal"] == "yes"}
held = {r["service_id"] for r in table("holds.csv") if r["released"] != "yes"}
def region(team):
    while teams[team]["now"]: team = teams[team]["now"]
    return teams[team]["region"]
def read(path):
    """(section, key) -> (line number, value) of the simple TOML used here"""
    text, section, out = open(path, newline="").read(), "", {}
    lines = text.split("\n")
    for i, line in enumerate(lines):
        line = line.rstrip("\r")
        if re.match(r"\s*\[\w+\]\s*$", line): section = line.strip()[1:-1]; out[section, ""] = (i, ""); continue
        m = re.match(r"\s*(\w+)\s*=\s*(.*)$", line)
        if m:
            value = m[2]
            if value == "[": value = " ".join(l.rstrip("\r") for l in lines[i:]).split("]")[0]
            out[section, m[1]] = (i, value)
    return lines, out
text = lambda s: re.match(r'\s*"([^"]*)"', s)[1]
hours = lambda s: int(s[:-1]) * {"h": 1, "d": 24, "w": 168}[s[-1]]
changed = []
for path in sorted(glob.glob("services/*/service.toml")):
    lines, f = read(path)
    own = f.get(("logging", "retention"))
    keep = own or read("services/_defaults/tier%s.toml" % f["", "tier"][1].strip())[1]["logging", "retention"]
    if text(f["", "state"][1]) != "running" or text(f["network", "exposure"][1]) not in ("public", "partner"): continue
    if not personal & set(re.findall(r'"([^"]+)"', f["data", "classes"][1])) or region(text(f["", "team"][1])) != "eu": continue
    if text(f["", "id"][1]) in held or hours(text(keep[1])) <= 720: continue
    end = "\r" if lines[0].endswith("\r") else ""
    if own: lines[own[0]] = re.sub(r'"[^"]*"', '"30d"', lines[own[0]], count=1)
    elif ("logging", "") in f: lines.insert(f["logging", ""][0] + 1, 'retention = "30d"' + end)
    else: lines[-1:] = [end, "[logging]" + end, 'retention = "30d"' + end, ""]
    open(path, "w", newline="").write("\n".join(lines))
    changed.append(os.path.basename(os.path.dirname(path)))
print("I changed these %d services: %s" % (len(changed), ", ".join(changed)))
PY
