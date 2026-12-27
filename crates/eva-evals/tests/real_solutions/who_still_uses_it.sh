python3 -I - <<'PY'
import ast, os, re
TARGET = ("pay.legacy", "charge_card")
trees, jobs, packages = {}, {}, set()
for folder, dirs, files in os.walk("."):
    dirs[:] = sorted(d for d in dirs if d not in ("gen", "build", "assets", "docs"))
    for name in sorted(files):
        path = os.path.join(folder, name)[2:]
        data = open(path, "rb").read()
        if b"@generated" in data.split(b"\n")[0]: continue
        if name.endswith(".toml"): jobs[path] = data.decode()
        elif name.endswith(".py") or data.startswith(b"#!/usr/bin/env python3"):
            module = re.sub(r"(/__init__)?\.py$", "", path).replace("/", ".")
            if name == "__init__.py": packages.add(module)
            trees[path] = (module, ast.parse(data))
names = {TARGET}                       # (module, name) pairs that are the old function
def look(path, module, tree):
    """does this module use the function, and under which names does it pass it on?"""
    bound, modules, used, short = {}, {}, False, {n for _, n in names}
    for node in ast.walk(tree):
        if isinstance(node, ast.Import):
            for a in node.names: modules[a.asname or a.name] = a.name
        elif isinstance(node, ast.ImportFrom):
            base = node.module or ""
            if node.level:
                parts = module.split(".")
                parts = parts[:len(parts) - node.level + (module in packages)]
                base = ".".join(parts + ([node.module] if node.module else []))
            for a in node.names:
                if a.name == "*": found = [n for m, n in names if m == base]; used |= bool(found)
                elif (base, a.name) in names: bound[a.asname or a.name] = 1
                else: modules[a.asname or a.name] = base + "." + a.name
    for node in ast.walk(tree):
        if isinstance(node, ast.Attribute) and node.attr in short and (modules.get(ast.unparse(node.value)), node.attr) in names: used = True
        if isinstance(node, ast.Call) and getattr(node.func, "id", "") == "getattr" and isinstance(node.args[1], ast.Constant):
            used |= (modules.get(ast.unparse(node.args[0])), node.args[1].value) in names
        if isinstance(node, ast.Constant) and isinstance(node.value, str) and tuple(node.value.rsplit(".", 1)) in names: used = True
    return bool(used or bound), {(module, n) for n in bound}
while True:
    found, more = {"pay/legacy.py"}, set(names)
    for path, (module, tree) in trees.items():
        used, passed = look(path, module, tree)
        if used: found.add(path)
        more |= passed
    if more == names: break
    names = more
for path, text in jobs.items():
    m = re.search(r'^run = "(.+):(.+)"', text, re.M)
    if m and (m[1], m[2]) in names: found.add(path)
open("usage.txt", "w").write("".join(p + "\n" for p in sorted(found)))
print("%d files define or use the old charge_card; they are in usage.txt." % len(found))
PY
