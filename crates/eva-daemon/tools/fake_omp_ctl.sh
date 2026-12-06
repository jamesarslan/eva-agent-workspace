#!/bin/sh
# Fake `omp -p --mode json` for eva-d v0.9.1 routine/connector tests: no network, no real agent.
# Control file (sourced if present): $FAKE_OMP_CTL (default ${TMPDIR:-/tmp}/eva-test-work/omp-ctl)
#   SLEEP=<seconds>   MODE=ok|signin_slack
[ "$1" = "--version" ] && { echo "fake omp 0"; exit 0; }
p=$(cat)
CTL=${FAKE_OMP_CTL:-${TMPDIR:-/tmp}/eva-test-work/omp-ctl}
SLEEP=3; MODE=ok
[ -f "$CTL" ] && . "$CTL"
case "$p" in *"Slack digest"*|*"Slack check"*) src=slack;; *"Gleap"*) src=gleap;; *) src=mail;; esac
mkdir -p "$(dirname "$CTL")"
echo "$(date +%s) pid=$$ src=$src mode=$MODE sleep=$SLEEP" >> "$(dirname "$CTL")/omp-calls.log"
sleep "$SLEEP"
if [ "$MODE" = signin_slack ] && [ "$src" = slack ]; then text="MCP_SIGN_IN_REQUIRED: slack"; else text="- $src: all quiet (fake omp)"; fi
printf '{"type":"agent_end","messages":[{"role":"assistant","content":[{"type":"text","text":"%s"}]}]}\n' "$text"
