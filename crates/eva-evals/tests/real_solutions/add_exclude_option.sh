set -e
python3 - <<'PY'
def change(path, *pairs):
    text = open(path).read()
    for old, new in pairs:
        assert old in text, (path, old)
        text = text.replace(old, new)
    open(path, "w").write(text)
change("settings.py",
    ('DEFAULTS = {', 'DEFAULTS = {"exclude": [], '),
    ('def convert(name, text):\n', 'def convert(name, text):\n    if name == "exclude":\n        parts = text if isinstance(text, list) else text.split(",")\n        return [part.strip() for part in parts if part.strip()]\n'),
    ('        if getattr(args, name):', '        profile = f"profile {args.profile}"\n        if getattr(args, name) is not None:'),
    ('        elif environ.get(env_name):', '        elif environ.get(env_name) is not None:'),
    ('config.get(f"profile {args.profile}", name, fallback=None):', 'config.get(profile, name, fallback=None) is not None:'),
    ('config.get("sizes", name, fallback=None):', 'config.get("sizes", name, fallback=None) is not None:'))
change("scan.py",
    ('import os\n', '''import fnmatch
import os


def excluded(path, patterns):
    for pattern in patterns:
        if pattern.endswith("/"):
            if fnmatch.fnmatchcase(path, pattern + "*"):
                return True
        elif fnmatch.fnmatchcase(path if "/" in pattern else path.split("/")[-1], pattern):
            return True
    return False
'''),
    ('def list_files(folder, min_size=0):', 'def list_files(folder, min_size=0, exclude=()):'),
    ('''            if size >= min_size:
                found.append((os.path.relpath(path, folder).replace(os.sep, "/"), size))''',
     '''            relative = os.path.relpath(path, folder).replace(os.sep, "/")
            if size >= min_size and not excluded(relative, exclude):
                found.append((relative, size))'''),
    ('''def totals(folder):
    """(number of files, bytes)"""
    count = size = 0
    for here, folders, names in os.walk(folder):
        count += len(names)
        size += sum(os.path.getsize(os.path.join(here, name)) for name in names)
    return count, size''', '''def totals(folder, exclude=()):
    """(number of files, bytes)"""
    files = list_files(folder, 0, exclude)
    return len(files), sum(size for _, size in files)'''),
    ('def per_folder(folder):', 'def per_folder(folder, exclude=()):'), ('in list_files(folder):', 'in list_files(folder, 0, exclude):'))
change("sizes.py",
    ('    parser.add_argument("--format")\n', '    parser.add_argument("--exclude", action="append", metavar="PATTERN")\n    parser.add_argument("--format")\n'),
    ('            print(f"{name} = {value} ({place})")', '            if isinstance(value, list):\n                value = ", ".join(value)\n            print(f"{name} = {value} ({place})" if value != "" else f"{name} = ({place})")'),
    ('value["min_size"])', 'value["min_size"], value["exclude"])'), ('totals(args.folder)', 'totals(args.folder, value["exclude"])'),
    ('per_folder(args.folder)', 'per_folder(args.folder, value["exclude"])'))
change("README.md", ('| `--format NAME`', '| `--exclude PATTERN` | `exclude` | `SIZES_EXCLUDE` | nothing | files to leave out; repeat the option, or separate patterns with commas in the config file and the environment |\n| `--format NAME`'))
PY
echo "Added the exclude setting: command line, environment, profile, config file, --print-settings and README."
