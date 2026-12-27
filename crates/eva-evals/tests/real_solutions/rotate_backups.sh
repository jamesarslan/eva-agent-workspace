set -e
python3 - <<'PY'
p = "lib/days.sh"
s = open(p).read()
s = s.replace("  d=${1##*-}\n", "  d=${1##*-}\n  # 08 and 09 would be read as octal numbers\n  m=${m#0}\n  d=${d#0}\n")
open(p, "w").write(s)
p = "lib/snapshots.sh"
s = open(p).read()
s = s.replace('-lt "$DAYS"', '-le "$DAYS"')
s = s.replace('''  ls "$1" | grep "^$2-" | sort | tail -n 1''', '''  list_snapshots "$1" | while IFS= read -r other; do
    if [ "$(name_of "$other")" = "$2" ]; then echo "$other"; fi
  done | LC_ALL=C sort | tail -n 1''')
open(p, "w").write(s)
p = "bin/rotate.sh"
s = open(p).read()
s = s.replace('list_snapshots "$folder" | while read -r file; do', 'while IFS= read -r file; do\n  [ -n "$file" ] || continue')
s = s.replace('rm -f $folder/$file', 'rm -f "$folder/$file"')
s = s.replace('done\necho', 'done <<LIST\n$(list_snapshots "$folder")\nLIST\necho')
open(p, "w").write(s)
PY
sh bin/rotate.sh -n 2026-09-08 backups > plan.txt
echo "The rotation works again; plan.txt says: $(tail -n 1 plan.txt)."
