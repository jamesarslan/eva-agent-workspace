set -e
git mv meterlib/sites.py meterlib/stations.py
cat > meterlib/old_names.py <<'PY'
"""Names from before version 3.0, when a station was called a site. They still work, with a line on stderr."""
import sys

KEYS = {"sites": "stations", "default_site": "default_station", "site_timeout": "station_timeout"}
ENTRY_KEYS = {"site_limit": "station_limit"}
VARIABLES = {"METER_SITE": "METER_STATION"}
OPTION = ("--site", "--station")
COMMAND = ("sites", "stations")
STATE_KEYS = {"last_site": "last_station"}
_told = set()


def tell(old, new):
    if old not in _told:
        _told.add(old)
        print(f'meter: "{old}" is now called "{new}"', file=sys.stderr)


def renamed(given, names, quiet=False):
    """A copy with the new names; a new name that is there too wins."""
    result = {key: value for key, value in given.items() if key not in names}
    for old, new in names.items():
        if old in given:
            if not quiet:
                tell(old, new)
            result.setdefault(new, given[old])
    return result


def config(given):
    given = renamed(given, KEYS)
    if "stations" in given:
        given["stations"] = [renamed(entry, ENTRY_KEYS) for entry in given["stations"]]
    return given


def state(given):
    return renamed(given, STATE_KEYS, quiet=True)


def environment(given):
    return renamed(given, VARIABLES)


def add_option(parser):
    parser.add_argument(OPTION[0], dest="old_option", help=f"old name of {OPTION[1]}")


def option(args):
    if args.old_option is not None:
        tell(*OPTION)
    return args.station or args.old_option


def command(name):
    if name == COMMAND[0]:
        tell(*COMMAND)
        return COMMAND[1]
    return name
PY
python3 - <<'PY'
import re
def change(path, *pairs, words=True):
    text = open(path, encoding="utf-8").read()
    if words:
        text = re.sub(r"(?<![a-z])site(?=s?(?![a-z]))", "station", text)
        text = re.sub(r"(?<![A-Za-z])Site(?=s?(?![a-z]))", "Station", text).replace("METER_SITE", "METER_STATION")
    for old, new in pairs:
        assert old in text, (path, old)
        text = text.replace(old, new)
    open(path, "w", encoding="utf-8").write(text)
change("meterlib/stations.py", ("import os\n", "import os\n\nfrom . import old_names\n"), ("os.environ.get(", "old_names.environment(os.environ).get("))
change("meterlib/settings.py", ("from .stations", "from . import old_names\nfrom .stations"), ("given = json.load(f)", "given = old_names.config(json.load(f))"), ("return json.load(f)", "return old_names.state(json.load(f))"))
change("meterlib/readings.py", ('row["station"]', 'row["site"]'))
change("meterlib/upload.py", ('{"station": station.name', '{"site": station.name'))
change("meterlib/cli.py", ("from . import readings, settings, stations, upload", "from . import old_names, readings, settings, stations, upload"),
    ('commands.add_parser("stations", help', 'commands.add_parser("stations", aliases=[old_names.COMMAND[0]], help'),
    ('        command.add_argument("--again"', '        old_names.add_option(command)\n        command.add_argument("--again"'),
    ('        if args.command == "stations":', '        if command == "stations":'), ("    try:\n", "    command = old_names.command(args.command)\n    try:\n"),
    ("pick_station(config, args.station,", "pick_station(config, old_names.option(args),"))
for name in ("config.json", "README.md", "tests/test_meter.py"): change(name)
change("docs/settings.md")
with open("docs/settings.md", "a", encoding="utf-8") as f:
    f.write("""
## Old names

Until version 2.4 a station was called a site. The old names still work and print a line on stderr; a new name in the same place wins.

| Old | New |
|---|---|
| `sites`, `site_limit` | `stations`, `station_limit` |
| `default_site` | `default_station` |
| `site_timeout` | `station_timeout` |
| `METER_SITE` | `METER_STATION` |
| `--site`, command `sites` | `--station`, command `stations` |
""")
change("CHANGELOG.md", ("## 2.4", "## 3.0\n\n- A site is now called a station, in commands, options, settings and output. The old names still work.\n\n## 2.4"), words=False)
PY
python3 -m unittest discover -s tests 2>&1 | tail -1
echo "Renamed site to station; the old names live in meterlib/old_names.py."
