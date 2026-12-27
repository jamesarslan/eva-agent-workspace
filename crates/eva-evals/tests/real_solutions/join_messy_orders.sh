python3 -I - <<'PY'
import csv, json, re
from decimal import Decimal as D
number = lambda text: int(re.sub(r"\D", "", text)) if re.search(r"\d", text) else None
customers = {number(r["customer_id"]): r for r in csv.DictReader(open("data/customers.csv", encoding="cp1252", newline=""))}
def final(x):
    while customers[x]["merged_into"].strip(): x = number(customers[x]["merged_into"])
    return x
orders = {}
for r in csv.DictReader(open("data/orders.csv", encoding="utf-8-sig", newline=""), delimiter=";"):
    _, year, no = r["order_no"].split("-")
    orders[int(year), int(no)] = (r["order_no"], number(r["customer"]), D(r["total"].replace(".", "").replace(",", ".")), r["status"].strip())
seen, paid, unmatched = set(), {}, []
for r in csv.DictReader(open("data/payments.csv", encoding="utf-8", newline="")):
    if r["payment_id"] in seen: continue
    seen.add(r["payment_id"])
    m = re.search(r"(20\d\d)\D+(\d+)", r["reference"])
    key = (int(m[1]), int(m[2])) if m else None
    if key not in orders: unmatched.append(r["payment_id"]); continue
    amount = D(r["amount"].replace(",", ""))
    paid[key] = paid.get(key, D(0)) + (amount if r["kind"] == "payment" else -amount)
regions = {r["region"]: D(0) for r in customers.values()}
revenue, unknown, over, missing, counted = {}, [], [], D(0), 0
for key, (name, who, total, status) in orders.items():
    if status == "cancelled": continue
    counted += 1
    if who in customers:
        who = final(who); regions[customers[who]["region"]] += total; revenue[who] = revenue.get(who, D(0)) + total
    else: unknown.append(name)
    rest = total - paid.get(key, D(0))
    if rest > 0: missing += rest
    if rest < 0: over.append(name)
top = sorted(revenue, key=lambda x: (-revenue[x], x))[:5]
json.dump({"orders_counted": counted, "revenue_by_region": {k: float(v) for k, v in regions.items()},
           "unknown_customer_orders": sorted(unknown), "open_balance": float(missing), "overpaid_orders": sorted(over),
           "unmatched_payments": sorted(unmatched),
           "top_customers": [{"customer_id": customers[x]["customer_id"], "name": customers[x]["name"], "revenue": float(revenue[x])} for x in top]},
          open("report.json", "w"), indent=1, ensure_ascii=False)
PY
echo "report.json is written."
