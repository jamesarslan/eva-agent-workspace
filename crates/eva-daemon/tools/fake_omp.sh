#!/bin/sh
# Fake `omp -p --mode json` for eva-d tests: no network, no real agent.
# Reads the prompt on stdin; sleeps by source; prints one agent_end NDJSON line.
p=$(cat)
[ -n "$FAKE_OMP_LOG" ] && printf '%s pid=%s args=%s\n' "$(date +%s)" "$$" "$*" >> "$FAKE_OMP_LOG"
case "$p" in
  *SLOWOMP*) sleep 60; text="- slow answer";;
  *"Read-only Slack check"*) sleep 4; text="- #bugs: release_v2 blocked on QA (Alex) — reply needed";;
  *"Read-only mail check"*|*"Read-only Gmail check"*) sleep 7; text="- gmail: invoice from the bank — pay by Friday";;
  *) sleep 3; text="- nothing notable";;
esac
printf '{"type":"agent_end","messages":[{"role":"assistant","content":[{"type":"text","text":"%s"}]}]}\n' "$text"
