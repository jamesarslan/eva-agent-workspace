set -e
cat > importers/amounts.py <<'PY'
"""The text of an amount as whole cents. What an importer does differently is a setting."""
import re
from decimal import ROUND_HALF_UP, Decimal


def parse_amount(text, *, decimal_comma=False, minus=("before",), plus=True, empty=None, word="", brackets=False,
                 decimals=None, rounding=ROUND_HALF_UP, shown="stripped", negative_error=False, only_commas_is_empty=False):
    """Raises ValueError with the text for the user.

    minus: where a minus may stand ("before", "after"); "many" allows any number of them in front.
    empty: the result for an empty text (None: refused). word: a currency that may stand anywhere.
    decimals: the most decimals allowed. shown: the text in an error is "raw", "stripped" or the bare "number".
    """
    raw, text = text, text.strip()
    number = text.replace(word, "") if word else text
    number = (number.replace(".", "").replace(",", ".") if decimal_comma else number.replace(",", "")).strip()
    if empty is not None and number in ("", "-"):
        return empty
    if not text or (only_commas_is_empty and not number):
        raise ValueError("amount is empty")
    negative = number.startswith("-")
    if negative and negative_error:
        raise ValueError(f"amount is negative: {text!r}")
    if brackets and number.startswith("(") and number.endswith(")"):
        negative, number = True, number[1:-1]
    elif "many" in minus:
        number = number.lstrip("-")
    elif negative or (plus and number.startswith("+")):
        number = number[1:]
    if "after" in minus and number.endswith("-"):
        negative, number = True, number[:-1]
    if not re.fullmatch(r"\d+(\.\d{1,%s})?" % (decimals or ""), number):
        raise ValueError(f"bad amount {dict(raw=raw, stripped=text, number=number)[shown]!r}")
    cents = int((Decimal(number) * 100).quantize(Decimal(1), rounding))
    return -cents if negative else cents
PY
python3 - <<'PY'
import re
def change(name, old_function, *pairs):
    path = f"importers/{name}.py"
    text = open(path).read()
    if old_function: text = re.sub(r"def %s\(.*?\n\n\n" % old_function, "", text, flags=re.S)
    text = re.sub(r"import re\n(from decimal import .*\n)", "", text)
    text = text.replace("from . import ImportProblem\n", "from . import ImportProblem\nfrom .amounts import parse_amount\n")
    for old, new in pairs:
        assert old in text, (name, old)
        text = text.replace(old, new)
    open(path, "w").write(text)
change("bank", "_amount", ("_amount(cells[2])", 'parse_amount(cells[2], decimal_comma=True, minus=("before", "after"))'))
change("cards", "parse_money", ("parse_money(amount)", "parse_amount(amount)"))
change("cash", "to_cents", ("to_cents(row", "parse_amount(row"), ('["amount"])}', '["amount"], **RULES)}'),
       ("\n\ndef read", '\n# also used by tools/check_drawer.py\nRULES = {"empty": 0, "plus": False, "rounding": "ROUND_HALF_EVEN", "shown": "number"}\n\n\ndef read'))
text = open("importers/online.py").read()
start, end = text.index("        number = amount.replace"), text.index("\n\n\ndef read")
open("importers/online.py", "w").write(text[:start] + '        self.cents = parse_amount(amount, word="EUR", brackets=True, shown="raw", only_commas_is_empty=True)' + text[end:])
change("online", None)
text = open("importers/payroll.py").read()
start, end = text.index("        number = amount.strip()"), text.index("    return result")
open("importers/payroll.py", "w").write(text[:start] + '''        try:
            cents = parse_amount(amount, plus=False, decimals=2, negative_error=True, only_commas_is_empty=True)
        except ValueError as error:
            raise ImportProblem(f"payroll, line {n}: {error}")
        result.append({"person": person, "cents": cents})
''' + text[end:])
change("payroll", None)
change("refunds", "_cents", ("_cents(amount)", '-abs(parse_amount(amount, minus=("many",), plus=False, rounding="ROUND_DOWN"))'))
path = "tools/check_drawer.py"
text = open(path).read().replace("from importers.cash import read, to_cents", "from importers.amounts import parse_amount\nfrom importers.cash import RULES, read").replace("to_cents(sys.argv[2])", "parse_amount(sys.argv[2], **RULES)")
open(path, "w").write(text)
PY
python3 tools/check_drawer.py data/cash.csv 41.10
echo "All six importers use parse_amount from importers/amounts.py."
