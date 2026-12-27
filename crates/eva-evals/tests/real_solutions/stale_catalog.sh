set -e
cat > catalogue/service.py <<'PY'
from copy import deepcopy

from catalogue.cache import Cache


class Catalogue:
    """The rules are in docs/cache.md."""

    def __init__(self, store, rates, cache=None):
        self.store = store
        self.rates = rates
        self.cache = cache or Cache()

    def product(self, sku, currency="EUR"):
        sku = sku.upper()
        return deepcopy(self.cache.get(("product", sku, currency), lambda: self._load(sku, currency)))

    def category(self, name, currency="EUR"):
        return deepcopy(self.cache.get(("category", name, currency),
                                       lambda: [self.product(sku, currency) for sku in self.store.skus_in(name)]))

    def save(self, row):
        row = dict(row, sku=row["sku"].upper())
        old = self.store.product(row["sku"])
        self.store.put(row)
        self._forget(row["sku"], {row["category"], old["category"] if old else row["category"]})

    def remove(self, sku):
        sku = sku.upper()
        old = self.store.product(sku)
        self.store.delete(sku)
        self._forget(sku, {old["category"]} if old else set())

    def set_rate(self, currency, rate):
        self.rates[currency] = rate
        self.cache.drop_where(lambda key: key[2] == currency)

    def _forget(self, sku, categories):
        for currency in self.rates:
            self.cache.drop(("product", sku, currency))
            for name in categories:
                self.cache.drop(("category", name, currency))

    def _load(self, sku, currency):
        row = self.store.product(sku)
        if row is not None:
            row["price"] = round(row["price"] * self.rates[currency])
        return row
PY
cat >> catalogue/cache.py <<'PY'

    def drop_where(self, test):
        for key in [key for key in self._items if test(key)]:
            del self._items[key]
PY
python3 - <<'PY'
p = "catalogue/night_import.py"
s = open(p).read()
s = s.replace("catalogue.store.put(", "catalogue.save(").replace("catalogue.store.delete(", "catalogue.remove(")
open(p, "w").write(s)
p = "catalogue/basket.py"
s = open(p).read()
s = s.replace('''    row = catalogue.product(sku, currency)
    if staff:
        row["price"] = row["price"] * 80 // 100
    return row["price"] * quantity''', '''    price = catalogue.product(sku, currency)["price"]
    if staff:
        price = price * 80 // 100
    return price * quantity''')
open(p, "w").write(s)
PY
echo "A change only dropped the euro product page. Now it drops the product and its old and new category in every currency, the import goes through the catalogue, and reads hand out copies."
