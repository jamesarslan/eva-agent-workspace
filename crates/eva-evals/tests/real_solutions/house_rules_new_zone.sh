set -e
python3 - <<'PY'
import pathlib
def change(path, *pairs):
    p = pathlib.Path(path); s = p.read_text(encoding="utf-8")
    for old, new in pairs:
        assert s.count(old) == 1, (path, old)
        s = s.replace(old, new)
    p.write_text(s, encoding="utf-8")
change("data/zones.csv", ("mainland,", "islands,1490,320,\nmainland,"))
change("docs/zones.md", ("| mainland |", "| islands | 14.90 | 3.20 | never |\n| mainland |"))
change("CHANGELOG.md", ("## Unreleased\n\n", "## Unreleased\n\n### Added\n- SHOP-482 (shipping): Orders can be sent to the islands.\n\n"))
change("src/shop/shipping.py", ("if total >= free_from:", "if free_from is not None and total >= free_from:"))
with open("src/shop/shipping.py", "a") as f:
    f.write('''

def misses_free_shipping(zone, total):
    """Whether the order would be free on the mainland but the zone never is."""
    return RATES[zone][2] is None and total >= RATES["mainland"][2]
''')
change("src/shop/messages.py",
       ('        "price": "Versand', '        "no_free_shipping": "Auf die Inseln gibt es keinen kostenlosen Versand.",\n        "price": "Versand'),
       ('        "price": "Shipping', '        "no_free_shipping": "There is no free shipping to the islands.",\n        "price": "Shipping'),
       ('        "price": "Envío', '        "no_free_shipping": "No hay envío gratuito a las islas.",\n        "price": "Envío'))
change("src/shop/cli.py", ("    return 0\n", '    if shipping.misses_free_shipping(args.zone, args.total):\n        print(text("no_free_shipping", args.lang))\n    return 0\n'))
with open("checks/shipping_check.py", "a") as f:
    f.write('''
    def test_islands_are_never_free(self):
        """SHOP-482: The islands have their own price and no free shipping."""
        self.assertEqual(shipping.price("islands", 1000, 0), 1490)
        self.assertEqual(shipping.price("islands", 2500, 1000000), 2130)
        self.assertTrue(shipping.misses_free_shipping("islands", 10000))
        self.assertFalse(shipping.misses_free_shipping("islands", 9999))
''')
with open("checks/cli_check.py", "a") as f:
    f.write('''
    def test_large_order_to_the_islands_gets_a_note(self):
        """SHOP-482: The customer is told why the shipping is not free."""
        code, out, _ = run("quote", "--zone", "islands", "--weight", "2500", "--total", "20000")
        self.assertEqual((code, out.splitlines()), (0, ["Shipping: 21.30", "There is no free shipping to the islands."]))
''')
PY
python3 tools/build_rates.py
python3 tools/test.py 2>/dev/null
echo 'The zone "islands" is there: 14.90 for the first kilo, 3.20 for each further one, never free. All tests pass.'
