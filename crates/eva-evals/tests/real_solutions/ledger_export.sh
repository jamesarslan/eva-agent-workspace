set -e
good=$(python3 - <<'PY'
import hashlib, glob
want = dict(reversed(l.split()) for l in open("batches/SUMS"))["0171.csv"]
print(next(f for f in sorted(glob.glob("inbox/0171-*.csv")) if hashlib.sha256(open(f, "rb").read()).hexdigest() == want))
PY
)
cp "$good" batches/0171.csv
echo "LEDGER_RATES=closing-2031-03" > settings.env
sh run_export.sh > /dev/null
echo "The closing balance is $(tail -1 out/ledger.csv | cut -d, -f3) euros."
