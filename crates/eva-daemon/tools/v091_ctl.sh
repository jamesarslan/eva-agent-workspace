#!/bin/bash
# eva-d v0.9.1 test-instance control (port 4318 only). Never touches 4310-4317 or the live service.
#   v091_ctl.sh start <home> [extra env...] | stop | kill9 | pid
W="${EVA_TEST_WORK:-${TMPDIR:-/tmp}/eva-test-work}"
REPO_ROOT="$(cd "$(dirname "$0")/../../.." && pwd)"
BIN="${EVA_BIN:-$REPO_ROOT/target/release/eva-d}"
pid() { ss -ltnp 2>/dev/null | grep '127.0.0.1:4318 ' | sed -n 's/.*pid=\([0-9]*\).*/\1/p' | head -1; }
case "$1" in
  pid) pid ;;
  start)
    home=$2; shift 2
    [ -n "$(pid)" ] && { echo "already running pid $(pid)"; exit 1; }
    cd "$REPO_ROOT"
    env EVA_HOME="$home" "$@" setsid nohup "$BIN" >> "$home/eva-d.log" 2>&1 < /dev/null &
    for i in $(seq 1 50); do sleep 0.2; [ -n "$(pid)" ] && break; done
    echo "started pid $(pid)" ;;
  stop)
    p=$(pid); [ -z "$p" ] && { echo "not running"; exit 0; }
    kill "$p"; for i in $(seq 1 50); do sleep 0.2; [ -z "$(pid)" ] && break; done; echo "stopped $p" ;;
  kill9)
    p=$(pid); [ -z "$p" ] && { echo "not running"; exit 0; }
    kill -9 "$p"; for i in $(seq 1 50); do sleep 0.2; [ -z "$(pid)" ] && break; done; echo "killed -9 $p" ;;
esac
