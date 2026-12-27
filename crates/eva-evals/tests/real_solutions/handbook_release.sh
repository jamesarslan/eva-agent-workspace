set -e
echo 3.8.0 > VERSION
python3 - <<'PY'
from pathlib import Path
def change(name, old, new):
    p = Path("pages") / name
    b = p.read_bytes(); assert old in b, name; p.write_bytes(b.replace(old, new, 1))
change("047-returns.md", b"order: 74", b"order: 47")
change("112-gift-cards.md", b"titel:", b"title:")
change("139-parcel-lockers.md", b"\xef\xbb\xbf", b"")
PY
python3 tools/build.py >&2
python3 - <<'PY'
import hashlib, json, re
from pathlib import Path
book = Path("dist/handbook.txt").read_bytes()
drafts = sorted(re.search(r"pages/(\S+): is a draft", l).group(1) for l in open("dist/build.log") if "is a draft" in l)
left = [l for l in open("dist/build.log") if l.startswith("left out")]
assert len(left) == len(drafts), left
json.dump({"version": "3.8.0", "pages": int(re.search(rb"(\d+) pages", book).group(1)), "drafts": drafts,
           "sha256": hashlib.sha256(book).hexdigest()}, open("release.json", "w"), indent=2)
PY
echo "I corrected pages/047-returns.md (order), pages/112-gift-cards.md (title) and pages/139-parcel-lockers.md (byte order mark)."
