#!/usr/bin/env bash
# The gates every change must pass before it is called done.
#   gates/run.sh            run all four gates
# Exit code 0 only when all pass. Nothing here touches a real install.
set -u
cd "$(dirname "$0")/.."
FAILED=()
step() { printf '\n== %s\n' "$1"; }
SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/eva-gates.XXXXXX")
trap 'rm -rf "$SCRATCH"' EXIT

# Tests must never read or write a real install: wb reads USERPROFILE before HOME,
# the daemon reads EVA_HOME.
export USERPROFILE="$SCRATCH/home" EVA_HOME="$SCRATCH/eva-home"
# Tests make thousands of small folders in the temporary folder and not all remove them. They go
# under the scratch folder, which is removed when the gates end, so nothing piles up in /tmp.
export TMPDIR="$SCRATCH/t"
mkdir -p "$USERPROFILE" "$EVA_HOME" "$TMPDIR"

step "1/4 build"
if cargo build --workspace --locked >"$SCRATCH/build.log" 2>&1; then
  tail -1 "$SCRATCH/build.log"
else
  tail -40 "$SCRATCH/build.log"; FAILED+=("build")
fi

step "2/4 tests"
if cargo test --workspace --locked >"$SCRATCH/test.log" 2>&1; then
  grep -E '^test result' "$SCRATCH/test.log"
else
  grep -E '^test result|FAILED|panicked|^error' "$SCRATCH/test.log" | head -40
  tail -30 "$SCRATCH/test.log"; FAILED+=("tests")
fi

step "3/4 secret scan"
if [ -x target/debug/wb ]; then
  target/debug/wb scan . || FAILED+=("secret scan")
else
  echo "wb was not built"; FAILED+=("secret scan")
fi

step "4/4 private names"
# The list of names that must never appear in this repository lives OUTSIDE it,
# so the list itself cannot leak. One term per line, # for comments.
LIST="${EVA_PRIVATE_NAMES:-$HOME/.config/eva-gates/private-names.txt}"
if [ -f "$LIST" ]; then
  grep -v -E '^[[:space:]]*(#|$)' "$LIST" >"$SCRATCH/terms"
  # git grep exits 0 on a match, 1 on no match, and above 1 when it could not search at all
  # (for example outside a Git repository). Only exit 1 means "none".
  names_rc=0
  git grep --untracked -n -i -I -F -f "$SCRATCH/terms" -- . >"$SCRATCH/names.log" 2>"$SCRATCH/names.err" || names_rc=$?
  if [ "$names_rc" -eq 0 ]; then
    cut -c1-180 "$SCRATCH/names.log" | head -60
    echo "$(wc -l <"$SCRATCH/names.log") line(s) name something private"; FAILED+=("private names")
  elif [ "$names_rc" -eq 1 ]; then
    echo "none"
  else
    head -3 "$SCRATCH/names.err"
    echo "the search itself failed (git grep exit $names_rc)"; FAILED+=("private names (search failed)")
  fi
elif [ "${EVA_GATES_REQUIRE_NAMES:-0}" = 1 ]; then
  echo "no list at $LIST"; FAILED+=("private names (list missing)")
else
  echo "SKIPPED: no list at $LIST"
fi

echo
if [ ${#FAILED[@]} -eq 0 ]; then echo "GATES PASSED"; exit 0; fi
printf 'GATES FAILED: %s\n' "$(IFS=,; echo "${FAILED[*]}")"; exit 1
