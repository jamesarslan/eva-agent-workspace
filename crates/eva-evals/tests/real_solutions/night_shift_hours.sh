set -e
cat > rota/days.py <<'PY'
from datetime import timedelta

from rota.clock import local


def split(shift):
    """Day, minutes and night minutes for each local day of a shift, minute by minute on the wall clock."""
    days, now = {}, shift.start
    while now < shift.end:
        wall = local(shift.site, now)
        day = days.setdefault(wall.strftime("%Y-%m-%d"), [0, 0])
        day[0] += 1
        day[1] += wall.hour >= 22 or wall.hour < 6
        now += timedelta(minutes=1)
    for day in sorted(days):
        yield day, days[day][0], days[day][1]
PY
python3 - <<'PY'
p = "rota/sites.py"
s = open(p).read()
s = s.replace('''    hours, minutes = text.split(":")
    return int(hours) * 60 + int(minutes)''', '''    hours, minutes = text.lstrip("+-").split(":")
    size = int(hours) * 60 + int(minutes)
    return -size if text.startswith("-") else size''')
s = s.replace("if moment > start:", "if moment >= start:")
open(p, "w").write(s)
p = "rota/report.py"
s = open(p).read()
s = s.replace('''        if first <= shift.start.strftime("%Y-%m-%d") <= last:
            add(sums, shift.worker, minutes(shift.end - shift.start), sum(night for _, _, night in split(shift)))''', '''        for day, worked, night in split(shift):
            if first <= day <= last:
                add(sums, shift.worker, worked, night)''').replace("import minutes, show", "import show")
open(p, "w").write(s)
PY
echo "w-03 in October: $(python3 -B -m rota total data/october.csv --from 2026-10-01 --to 2026-10-31 | grep w-03)"
