#!/bin/sh
# Fake Workbench CLI for eva-d Telegram tests: logs every call, never touches real runs.
[ -n "$FAKE_WB_LOG" ] && echo "$*" >> "$FAKE_WB_LOG"
case "$1" in
  status) echo '{"instances":[]}' ;;
  watch-events) echo '{"digest":[{"dedupe_key":"fake-k1","category":"pending_approval","run_id":"run-abc123","repo":"demo-repo","reason":"Ready to merge PR #12 <staging> & deploy"},{"dedupe_key":"fake-k2","category":"pending_approval","run_id":"run-def456","repo":"eva-runtime","reason":"Approve schema change"}]}' ;;
  approve|reject) echo "fake wb: $1 $2 ok" ;;
  doctor) echo '{}' ;;
  *) echo "fake wb: $*" ;;
esac
