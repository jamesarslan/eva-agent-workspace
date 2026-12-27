set -e
cat > stocklib/commands/move.py <<'PY'
from ..errors import BinLocked, NotPossible, UsageError
from ..store import whole_number

HELP = "move goods from one bin to another"


def add_arguments(parser):
    parser.add_argument("sku")
    parser.add_argument("qty", help="a whole number, or all")
    parser.add_argument("--from", dest="source", metavar="BIN", required=True)
    parser.add_argument("--to", dest="target", metavar="BIN", required=True)


def run(store, args):
    everything = args.qty.lower() == "all"
    qty = None if everything else whole_number(args.qty)
    if args.source.upper() == args.target.upper():
        raise UsageError("--from and --to are the same bin")
    sku, source, target = store.sku(args.sku), store.bin(args.source), store.bin(args.target)
    free = store.free(source, sku)
    if everything:
        qty = free
    if qty < 1 or free < qty:
        raise NotPossible(f"only {free} {sku} may leave {source}")
    if not store.fits(target, qty):
        raise NotPossible(f"no room for {qty} in {target}")
    for name in (source, target):
        if store.locked(name):
            raise BinLocked(f"{name} is locked")
    store.book("move", sku, source, -qty)
    store.book("move", sku, target, qty)
    goods = store.data["bins"][source]["goods"]
    if goods[sku] == 0:
        del goods[sku]
    store.save()
    bins = {name: store.amount(name, sku) for name in (source, target)}
    return {"sku": sku, "qty": qty, "bins": bins}, f"moved {qty} {sku} from {source} to {target}"
PY
python3 - <<'PY'
def change(path, old, new):
    text = open(path).read()
    assert old in text, path
    open(path, "w").write(text.replace(old, new, 1))
change("stocklib/commands/__init__.py", "import put", "import move, put")
change("stocklib/commands/__init__.py", '{"put"', '{"move": move, "put"')
change("docs/commands.md", "| `put SKU", "| `move SKU QTY --from BIN --to BIN` | moves goods from one bin to another; QTY can be `all` |\n| `put SKU")
change("CHANGELOG.md", "## Unreleased\n", "## Unreleased\n\n- New command `move`: goods go from one bin to another in one step.\n")
change("completion.txt", "put\n", "move\nput\n")
PY
echo "Added the move command, its documentation, the changelog line and the completion entry."
