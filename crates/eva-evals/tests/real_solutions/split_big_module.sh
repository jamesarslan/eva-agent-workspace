set -e
python3 -I - <<'PY'
# Cut the module into files by subject. Inside them everything of `billing` is looked up on the package at the
# moment it is used, so a value that somebody sets from outside keeps its effect.
import ast
import os

text = open("billing.py", encoding="utf-8").read()
lines = text.splitlines()
tree = ast.parse(text)
defs = {n.name: n for n in tree.body if isinstance(n, (ast.FunctionDef, ast.ClassDef))}
values = {t.id for n in tree.body if isinstance(n, ast.Assign) for t in n.targets}
shared = set(defs) | values


def source(name):
    node = defs[name]
    part = lines[node.lineno - 1:node.end_lineno]
    spots, drop = [], []
    for child in ast.walk(node):
        if isinstance(child, ast.Name) and child.id in shared:
            spots.append((child.lineno, child.col_offset, len(child.id), "billing." + child.id))
        elif isinstance(child, ast.Name) and child.id == "globals":
            spots.append((child.lineno, child.col_offset, len("globals()"), "vars(billing)"))
        elif isinstance(child, ast.Global):
            drop.append(child.lineno - node.lineno)
    for line, col, size, new in sorted(set(spots), reverse=True):
        old = part[line - node.lineno]
        # names inside f-strings have no exact place before Python 3.12: they are replaced below
        if old[col:col + size] in (new[8:], "globals()"):
            part[line - node.lineno] = old[:col] + new + old[col + size:]
    part = [l for i, l in enumerate(part) if i not in drop]
    out = "\n".join(part)
    if isinstance(node, ast.ClassDef):
        out = out.replace(":\n", ':\n    __module__ = "billing"  # saved files name the class so, also in the old office\n\n', 1)
    return out


vat = [n for n in defs if n.startswith("check_vat_")]
forms = [n for n in defs if n.startswith("address_") and n != "address_label"]
files = {
    "invoice": ("The invoice itself, its number and its sums.", ["BillingError", "Line", "Invoice", "now", "next_number", "invoice_total", "summary"]),
    "money": ("Currency, exchange rates and rounding.", ["set_currency", "rates", "convert", "_round", "format_money"]),
    "vat_a_f": ("VAT numbers, Austria to Finland.", vat[:7]),
    "vat_f_z": ("VAT numbers, France to Sweden.", vat[7:]),
    "address": ("Address labels.", ["countries", "address_label"]),
    "address_a_f": ("Address forms, Austria to Finland.", forms[:7]),
    "address_f_z": ("Address forms, France to Sweden.", forms[7:]),
    "files": ("Saved files and the command line.", ["save", "load", "main"]),
}
assert sorted(n for _, names in files.values() for n in names) == sorted(defs)
os.mkdir("billing")
for name, (about, names) in files.items():
    body = "\n\n\n".join(source(n) for n in names)
    head = [f"import {m}" for m in ("datetime", "json", "pickle") if m + "." in body]
    dec = [n for n in ("ROUND_HALF_UP", "Decimal") if n in body]
    if dec:
        head.append(f"from decimal import {', '.join(dec)}")
    with open(f"billing/{name}.py", "w", encoding="utf-8") as f:
        f.write(f'"""{about}"""\n' + "".join(h + "\n" for h in head) + ("\n" if head else "") + "import billing\n\n\n" + body + "\n")
first = [lines[n.lineno - 1:n.end_lineno] for n in tree.body if isinstance(n, ast.Assign)]
with open("billing/__init__.py", "w", encoding="utf-8") as f:
    f.write(lines[0] + "\n# The values below live here and nowhere else: jobs and tests set them from outside.\nimport os\nfrom decimal import Decimal\n\n")
    f.write("\n".join(l for part in first for l in part).replace("os.path.dirname(os.path.abspath(__file__))", "os.path.dirname(os.path.dirname(os.path.abspath(__file__)))") + "\n\n")
    for name, (_, names) in files.items():
        f.write(f"from .{name} import (\n    " + ",\n    ".join(", ".join(names[i:i + 6]) for i in range(0, len(names), 6)) + ",\n)\n")
with open("billing/__main__.py", "w", encoding="utf-8") as f:
    f.write("import sys\n\nfrom . import main\n\nsys.exit(main(sys.argv[1:]))\n")
os.remove("billing.py")
PY
# names inside f-strings
python3 -I - <<'PY'
import re
def change(path, *pairs):
    text = open(path, encoding="utf-8").read()
    for old, new in pairs: text = re.sub(old, new, text)
    open(path, "w", encoding="utf-8").write(text)
change("billing/invoice.py", (r"\{now\(\)", "{billing.now()"), (r"\{_counter", "{billing._counter"), (r"\{format_money\(", "{billing.format_money("))
change("billing/money.py", (r"\{_round\(", "{billing._round("), (r" \{currency\}", " {billing.currency}"))
PY
python3 -m unittest tests.test_billing 2>&1 | tail -1
python3 jobs/swiss.py
wc -l billing/*.py
echo "billing is a package now."
