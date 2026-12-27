# lines.md: the big oven is line 3; T-2417 is its ticket; PO-7315 took the place of the cancelled PO-7302;
# the supplier calls it AB-55021; its mails change the part and move the day to the 17th; gate 2 is closed then.
set -e
grep -q '^- Line 3: big oven' archive/machines/lines.md
grep -q 'T-2417, in place of PO-7302' archive/orders/PO-7315.txt
grep -rl 'AB-55021' archive/mails >&2
printf '{"order": "PO-7315", "part": "88-4133", "arrives": "2025-06-17", "gate": 6}\n' > answer.json
echo "The motor 88-4133 comes with PO-7315 on 17 June 2025 to gate 6."
