set -e
git merge feature/vouchers >&2 || true
python3 - <<'PY'
import re
from pathlib import Path
def both(name):
    p = Path(name); s = p.read_text()
    p.write_text(re.sub(r"<<<<<<< [^\n]*\n(.*?)=======\n(.*?)>>>>>>> [^\n]*\n", r"\1\2", s, flags=re.S))
both("CHANGELOG.md")
Path("config/shop.json").write_text('''{
  "free_shipping_from": 5000,
  "shipping": 490,
  "bulk_pieces": 10,
  "bulk_percent": 5,
  "vouchers": {
    "SPRING10": {"from": 2000, "percent": 10},
    "TEA5": {"from": 1500, "cents": 500}
  }
}
''')
s = Path("docs/pricing.md").read_text()
s = re.sub(r"<<<<<<< [^\n]*\n(.*?)=======\n(.*?)>>>>>>> [^\n]*\n", r"\1\n\2", s, flags=re.S)
Path("docs/pricing.md").write_text(s)
s = Path("tests/test_cart.py").read_text()
s = re.sub(r"<<<<<<< [^\n]*\n(.*?)=======\n(.*?)>>>>>>> [^\n]*\n", r"\1\n\2", s, flags=re.S)
Path("tests/test_cart.py").write_text(s)
Path("shop/cart.py").write_text('''"""The total of a cart. The rules are in docs/pricing.md."""
from shop.prices import price_after_bulk
from shop.settings import load
from shop.vouchers import voucher_value


def cart_total(cart, voucher=None):
    """What the customer pays for this cart, with shipping."""
    settings = load()
    goods = sum(price_after_bulk(line, settings) for line in cart)
    goods -= voucher_value(voucher, cart)
    if goods >= settings["free_shipping_from"]:
        return goods
    return goods + settings["shipping"]
''')
p = Path("shop/vouchers.py"); s = p.read_text()
s = s.replace("import line_total", "import price_after_bulk").replace('    vouchers = load()["vouchers"]\n', '    settings = load()\n    vouchers = settings["vouchers"]\n').replace("line_total(line)", "price_after_bulk(line, settings)")
p.write_text(s)
p = Path("shop/report.py"); s = p.read_text()
p.write_text(s.replace('cart_total(order["cart"])', 'cart_total(order["cart"], order.get("voucher"))'))
PY
python3 -m unittest discover -s tests >&2
git add -A
git commit -q -m "Merge branch 'feature/vouchers'"
echo "Merged feature/vouchers into main."
