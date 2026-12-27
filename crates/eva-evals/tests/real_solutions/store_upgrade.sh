set -e
python3 tools/upgrade_store.py --start-over --dates boston=mdy --dates hamburg=dmy --dates leeds=dmy --dates toronto=dmy --dates utrecht=dmy --comma hamburg --old keep >&2
test ! -s store/new/skipped.txt
echo "The new store has $(($(wc -l < store/new/orders.csv) - 1)) orders."
