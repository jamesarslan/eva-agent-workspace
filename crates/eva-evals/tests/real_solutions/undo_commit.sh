set -e
bad=$(git log --diff-filter=D --format=%H -1 -- shop/surcharges.py)
git revert --no-commit "$bad" >&2 || true
git checkout -q HEAD -- shop/shipping.py
[ ! -e shop/zones.py ] || git rm -qf shop/zones.py
git show HEAD:shop/places.py > shop/places.py
printf '\n\ndef kind_of(place):\n    return row_of(place)["kind"]\n' >> shop/places.py
git show HEAD:docs/shipping.md > docs/shipping.md
git show "$bad~1:docs/shipping.md" | sed -n '/^## Places/,$p' > part.txt
echo >> docs/shipping.md; cat part.txt >> docs/shipping.md; rm part.txt
git show HEAD:CHANGELOG.md | grep -v 'Shorter code' > CHANGELOG.md
python3 - <<'PY'
from pathlib import Path
def change(name, *pairs):
    p = Path(name); s = p.read_text()
    for a, b in pairs:
        assert s.count(a) == 1, (name, a); s = s.replace(a, b)
    p.write_text(s)
change("shop/surcharges.py", ("shop.zones", "shop.places"), ("4.50", "450"), ("3.20", "320"), ('"fehmarn"', '"FEHMARN"'))
change("tests/test_surcharges.py", ('"zermatt"), 3.20', '"ZERMATT"), 320'), ('"lofoten", 3), 14.20', '"LOFOTEN", 3), 1420'), ('"fehmarn"', '"FEHMARN"'))
change("shop/shipping.py", ("from shop.places import zone_of\n", "from shop.places import zone_of\nfrom shop.surcharges import surcharge\n"), ("    return price\n", "    return price + surcharge(place)\n"))
PY
python3 -m unittest discover -s tests >&2
git add -A
git commit -q -m "Revert \"Shorten the shipping code\"" -m "This reverts commit $bad."
echo "The commit to blame was $bad."
