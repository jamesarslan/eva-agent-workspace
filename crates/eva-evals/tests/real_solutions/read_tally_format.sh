set -e
cat > tally.py <<'PY'
"""Reader for tally files, see docs/tally-format.md."""
import re
from decimal import ROUND_HALF_UP, Decimal


class FormatError(Exception):
    def __init__(self, line, message):
        super().__init__(f"line {line}: {message}")
        self.line = line
        self.message = message


FIELDS = {"S": 5, "R": 5, "D": 3, "V": 2, "N": 2, "E": 3}
QTY = re.compile(r"[0-9]+(\.[0-9]{1,3})?")
PRICE = re.compile(r"[0-9]+(\.[0-9]{1,2})?")
CENT = Decimal("0.01")


def _lines(path):
    with open(path, "rb") as f:
        data = f.read()
    if data.startswith(b"\xef\xbb\xbf"):
        data = data[3:]
    raw = data.split(b"\n")
    if raw[-1] == b"":
        raw.pop()
    lines = []
    for number, line in enumerate(raw, 1):
        try:
            lines.append((line[:-1] if line.endswith(b"\r") else line).decode("utf-8"))
        except UnicodeDecodeError:
            raise FormatError(number, "not UTF-8")
    return lines


def _fields(text, line):
    fields, now, i = [], [], 0
    # (character, was it escaped): only plain spaces around a field are dropped
    while i < len(text):
        c = text[i]
        if c == "\\":
            i += 1
            if i == len(text) or text[i] not in "|\\n":
                raise FormatError(line, "unknown escape")
            now.append(("\n" if text[i] == "n" else text[i], True))
        elif c == "|":
            fields.append(now)
            now = []
        else:
            now.append((c, False))
        i += 1
    fields.append(now)
    result = []
    for field in fields:
        while field and field[0] in ((" ", False), ("\t", False)):
            field = field[1:]
        while field and field[-1] in ((" ", False), ("\t", False)):
            field = field[:-1]
        result.append("".join(c for c, _ in field))
    return result


def _value(name, text, line):
    if name == "item":
        return text
    if not (QTY if name == "qty" else PRICE).fullmatch(text) or (name == "qty" and Decimal(text) == 0):
        raise FormatError(line, f"bad {name}: {text!r}")
    return Decimal(text)


def read_tally(path):
    lines = _lines(path)
    at, till, ended = 0, None, False
    entries, cancelled, notes, defaults = [], set(), [], {}
    day, before = 0, ""

    def clock(text, line):
        nonlocal day, before
        if not re.fullmatch(r"([01][0-9]|2[0-3]):[0-5][0-9]", text):
            raise FormatError(line, f"bad time: {text!r}")
        if text < before:
            day += 1
        before = text
        return text

    while at < len(lines):
        start, text = at + 1, lines[at]
        at += 1
        if not text.strip(" \t") or text.lstrip(" \t").startswith("#"):
            continue
        while text.endswith("\\") and not text.endswith("\\\\"):
            if at == len(lines):
                raise FormatError(start, "the last line cannot go on")
            text = text[:-1] + lines[at].lstrip(" \t")
            at += 1
        if till is None:
            match = re.fullmatch(r"TALLY 2 ([A-Z0-9]{1,8})", text)
            if not match:
                raise FormatError(start, "not a tally file of version 2")
            till = match.group(1)
            continue
        if ended:
            raise FormatError(start, "record after the end")
        kind, *rest = _fields(text, start)
        if FIELDS.get(kind) != len(rest) + 1:
            raise FormatError(start, "unknown record or wrong number of fields")
        left = [e for e in entries if e["no"] not in cancelled]
        if kind in "SR":
            time = clock(rest[0], start)
            values = {}
            for name, given in zip(("item", "qty", "price"), rest[1:]):
                given = given or defaults.get(name, "")
                if not given:
                    raise FormatError(start, f"{name} is missing")
                values[name] = _value(name, given, start)
            amount = (values["qty"] * values["price"]).quantize(CENT, ROUND_HALF_UP)
            entries.append({"no": len(entries) + 1, "kind": "sale" if kind == "S" else "return", "day": day, "time": time,
                            **values, "amount": amount if kind == "S" else -amount})
        elif kind == "D":
            name, given = rest
            if name not in ("item", "qty", "price"):
                raise FormatError(start, f"no default for {name!r}")
            if given:
                _value(name, given, start)
            defaults[name] = given
        elif kind == "V":
            if not re.fullmatch("[0-9]+", rest[0]) or int(rest[0]) not in [e["no"] for e in left]:
                raise FormatError(start, "no such entry to cancel")
            cancelled.add(int(rest[0]))
        elif kind == "N":
            time, body = clock(rest[0], start), []
            while True:
                if at == len(lines):
                    raise FormatError(start, "the note has no end")
                line = lines[at]
                at += 1
                if line == ".":
                    break
                body.append(line[1:] if line.startswith(".") else line)
            notes.append({"day": day, "time": time, "text": "\n".join(body)})
        else:
            total = sum((e["amount"] for e in left), Decimal("0.00"))
            if not re.fullmatch("[0-9]+", rest[0]) or int(rest[0]) != len(left):
                raise FormatError(start, "wrong count")
            if not PRICE.fullmatch(rest[1][1:] if rest[1].startswith("-") else rest[1]) or Decimal(rest[1]) != total:
                raise FormatError(start, "wrong total")
            ended = True
    if not ended:
        raise FormatError(max(len(lines), 1), "the end record is missing")
    return {"till": till, "entries": [e for e in entries if e["no"] not in cancelled], "notes": notes, "total": total}
PY
python3 report.py samples/day1.tally
python3 report.py samples/day2.tally
echo "read_tally is written and works for both samples."
