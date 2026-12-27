set -e
cat > checks.py <<'PY'
"""The checks of docs/booking-rules.md. Limits and texts are read when a form comes in."""
import datetime
import json
import os
import re

import clock

HERE = os.path.dirname(os.path.abspath(__file__))
FIELDS = ("name", "email", "date", "nights", "rooms", "guests", "voucher")


def _json(*parts):
    try:
        with open(os.path.join(HERE, *parts), encoding="utf-8") as f:
            return json.load(f)
    except FileNotFoundError:
        return {}


def _text(code, lang, values):
    names = [lang, lang.split("-")[0], "en"]
    for name in names:
        text = _json("messages", name + ".json").get(code) if re.fullmatch("[A-Za-z-]+", name) else None
        if text is not None:
            break
    if isinstance(text, dict):
        text = text["one" if values.get("rooms") == 1 else "other"]
    return text.format(**values)


def check(form, lang):
    limits = _json("limits.json")
    value = {name: (form.get(name) or "").strip() for name in FIELDS}
    found = {}

    def problem(field, what, **values):
        if field not in found:
            typed = values.get("value", value.get(field, ""))
            values["value"] = typed[:20] + "…" if len(typed) > 20 else typed
            code = f"{field}.{what}"
            found[field] = {"field": field, "code": code, "message": _text(code, lang, values)}

    for name in FIELDS[:-1]:
        if not value[name]:
            problem(name, "required")
    if len(value["name"]) > limits["name_max"]:
        problem("name", "too_long", max=limits["name_max"])
    before, _, after = value["email"].partition("@")
    if not before or "@" in after or re.search(r"\s", value["email"]) or "." not in after or after[0] == "." or after[-1] == ".":
        problem("email", "invalid")
    try:
        if not re.fullmatch("[0-9]{4}-[0-9]{2}-[0-9]{2}", value["date"]):
            raise ValueError
        day = datetime.date.fromisoformat(value["date"])
        last = clock.today() + datetime.timedelta(days=limits["days_ahead"])
        if day < clock.today():
            problem("date", "past")
        elif day > last:
            problem("date", "too_far", last=last.isoformat())
    except ValueError:
        problem("date", "invalid")
    number = {}
    for name in ("nights", "rooms", "guests"):
        if not re.fullmatch("[0-9]+", value[name]):
            problem(name, "invalid")
            continue
        number[name] = int(value[name])
        most = limits.get(name + "_max")
        if number[name] < 1 or (most is not None and number[name] > most):
            problem(name, "range", min=1, max=most)
    if "rooms" not in found and "guests" not in found:
        most = limits["guests_per_room"] * number["rooms"]
        if number["guests"] > most:
            problem("guests", "too_many", max=most, rooms=number["rooms"])
    if value["voucher"]:
        if not re.fullmatch("[A-Za-z]{3}-[0-9]{4}", value["voucher"]):
            problem("voucher", "invalid")
        elif "nights" not in found and number["nights"] < limits["voucher_min_nights"]:
            problem("voucher", "nights", value=value["voucher"].upper(), min=limits["voucher_min_nights"])
    errors = [found[name] for name in FIELDS if name in found]
    for name in sorted(set(form) - set(FIELDS)):
        errors.append({"field": name, "code": "form.unknown", "message": _text("form.unknown", lang, {"field": name})})
    return errors
PY
python3 - <<'PY'
text = open("app.py").read()
text = text.replace("import clock\n", "import checks\n")
text = text.replace("    booking = {", "    errors = checks.check(form, lang)\n    if errors:\n        return 422, {\"errors\": errors}\n    booking = {")
text = text.replace('form.get("voucher", "")', '(form.get("voucher") or "")')
open("app.py", "w").write(text)
open("tests/test_app.py", "a").write('''
    def test_empty_form(self):
        status, body = app.handle({})
        self.assertEqual(status, 422)
        self.assertEqual([e["field"] for e in body["errors"]], ["name", "email", "date", "nights", "rooms", "guests"])

    def test_too_many_guests(self):
        status, body = app.handle(dict(GOOD, guests="4"))
        self.assertEqual(body["errors"][0]["message"], "One room is for up to 3 guests.")
''')
PY
python3 -m unittest discover -s tests 2>&1 | tail -1
echo "The checks are in checks.py and app.handle uses them."
