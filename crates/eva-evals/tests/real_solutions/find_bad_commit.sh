set -e
T=$(mktemp -d)
printf '2026-06-03 10:05:00;v-031;/pricing;Firefox\n2026-06-04 10:12:00;v-031;/pricing;Firefox\n' > "$T/two.csv"
cat > "$T/try.sh" <<SH
out=\$(python3 -B -m visits top "$T/two.csv" 2>/dev/null) || exit 125
case "\$(echo "\$out" | head -1)" in *" 2 "*) exit 0;; esac
exit 1
SH
git bisect start main v1.4 >/dev/null 2>&1
git bisect run sh "$T/try.sh" >/dev/null 2>&1
bad=$(git rev-parse --short refs/bisect/bad)
subject=$(git log -1 --format=%s refs/bisect/bad)
git bisect reset >/dev/null 2>&1 || git checkout -q main
python3 - <<'PY'
p = "visits/timing.py"
s = open(p).read()
s = s.replace("(later - earlier).seconds", "(later - earlier).total_seconds()")
open(p, "w").write(s)
PY
cat > tests/test_timing.py <<'PY'
import os
import sys
import unittest
from datetime import datetime

sys.path.insert(0, os.path.join(os.path.dirname(__file__), ".."))
from visits import ranking, sessions

ROWS = [(datetime(2026, 6, 3, 10, 5), "a", "/", "Firefox"), (datetime(2026, 6, 4, 10, 12), "a", "/", "Firefox")]


class NextDay(unittest.TestCase):
    def test_top(self):
        self.assertEqual(ranking.count(ROWS), [("/", 2)])

    def test_sessions(self):
        self.assertEqual(sessions.count(ROWS), [("a", 2)])
PY
rm -rf "$T"
git add visits tests
git commit -qm "Count a visit on the next day as a new visit"
echo "The time check ignored whole days (.seconds instead of .total_seconds()); top uses it since \"$subject\"."
echo "commit: $bad"
