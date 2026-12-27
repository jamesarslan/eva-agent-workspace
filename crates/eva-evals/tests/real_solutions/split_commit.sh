set -e
wip=$(git log --format=%H --grep='^wip$')
git stash -q
git tag old-main main
git checkout -q --detach "$wip~1"
git checkout -q "$wip" -- README.md CHANGELOG.md shop/orders.py tests/test_orders.py
python3 - <<'PY'
import re
from pathlib import Path
def cut(name, *parts):
    p = Path(name); s = p.read_text()
    for a, b in parts:
        assert s.count(a) == 1, (name, a); s = s.replace(a, b)
    p.write_text(s)
cut("README.md", ("`export_csv` writes one row for each order, for the bookkeeping program.\n", ""))
cut("CHANGELOG.md", ("- Orders can be exported as CSV.\n", ""))
cut("shop/orders.py", ("import csv\n", ""), ('CSV_COLUMNS = ("number", "net", "tax", "gross")\n', ""))
s = Path("shop/orders.py").read_text()
Path("shop/orders.py").write_text(re.sub(r"def export_csv.*?\n\n\n", "", s, flags=re.S))
cut("tests/test_orders.py", ("import tempfile\n", ""), ("from pathlib import Path\n", ""), ("import export_csv, ", "import "))
s = Path("tests/test_orders.py").read_text()
Path("tests/test_orders.py").write_text(re.sub(r"    def test_export_csv.*?\n\n", "", s, flags=re.S))
PY
python3 -m unittest discover -s tests >&2
git commit -q -am "Round half cents up"
git checkout -q "$wip" -- .
git commit -q -m "Export orders as CSV"
git cherry-pick old-main~1 old-main >&2
git branch -f main HEAD
git checkout -q main
git tag -d old-main >&2
git stash pop -q
echo "The commit is split in two."
