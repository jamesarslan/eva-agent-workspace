set -e
cat > ledger/source.py <<'PY'
import codecs


def pieces(path, size=256):
    """The text of the file in pieces, so that a large export does not have to fit into memory."""
    decoder = codecs.getincrementaldecoder("utf-8")()
    with open(path, "rb") as f:
        while True:
            data = f.read(size)
            yield decoder.decode(data, final=not data)
            if not data:
                return
PY
cat > ledger/records.py <<'PY'
def lines(pieces):
    """Each line without its line end."""
    rest = ""
    for piece in pieces:
        *whole, rest = (rest + piece).split("\n")
        for line in whole:
            yield line[:-1] if line.endswith("\r") else line
    if rest:
        yield rest


def open_quote(text):
    """Whether a quoted field is still open at the end of the text."""
    quoted, start, i = False, True, 0
    while i < len(text):
        c = text[i]
        if quoted:
            if c == '"' and text[i + 1:i + 2] == '"':
                i += 1
            elif c == '"':
                quoted = False
        elif c == '"' and start:
            quoted = True
        start = not quoted and c == ";"
        i += 1
    return quoted


def records(pieces):
    """Line number and text of each entry or note. An entry goes on while a quoted field is open."""
    first, text = 0, None
    for number, line in enumerate(lines(pieces), 1):
        if text is None:
            first, text = number, line
        else:
            text += "\n" + line
        if text.startswith("#") or not open_quote(text):
            yield first, text
            text = None
    if text is not None:
        yield first, text
PY
cat > ledger/fields.py <<'PY'
import re

QUOTED = re.compile(r'"((?:[^"]|"")*)"?')


def split_fields(text):
    out, at = [], 0
    while True:
        quoted = QUOTED.match(text, at)
        end = text.find(";", quoted.end() if quoted else at)
        end = len(text) if end < 0 else end
        out.append(quoted.group(1).replace('""', '"') if quoted else text[at:end].strip())
        if end == len(text):
            return out
        at = end + 1
PY
cat > ledger/amounts.py <<'PY'
def to_cents(text):
    """1.250,75 -> 125075"""
    text = text.strip()
    euros, _, cents = text.lstrip("-").replace(".", "").partition(",")
    value = int(euros) * 100 + int((cents + "00")[:2])
    return -value if text.startswith("-") else value
PY
echo "The balance for April is $(python3 -B -m ledger balance data/april.csv)."
