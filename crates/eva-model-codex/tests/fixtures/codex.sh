#!/bin/sh
# A made-up `codex` for tests. It answers like the app server of a ChatGPT plan and writes down
# next to itself what it was asked. The file `account` next to it says whose sign-in it has.
here=$(dirname "$0")
if [ "$1" = login ]; then echo "Logged in using ChatGPT"; exit 0; fi
[ "$*" = app-server ] || exit 9
echo "${CODEX_HOME:-usual}" >> "$here/started"
while IFS= read -r line; do
    id=$(printf '%s\n' "$line" | sed -n 's/^{"id":\([0-9]*\),.*/\1/p')
    result='{}'
    case "$line" in
        *'"method":"account/read"'*) result="{\"userId\":\"$(cat "$here/account" 2>/dev/null)\",\"account\":{\"type\":\"chatgpt\",\"planType\":\"plus\"}}" ;;
        *'"method":"model/list"'*) result='{"data":[{"model":"demo-large","isDefault":true,"supportedReasoningEfforts":[{"reasoningEffort":"low"},{"reasoningEffort":"high"}]},{"model":"demo-small","supportedReasoningEfforts":[{"reasoningEffort":"low"}]}]}' ;;
        *'"method":"thread/start"'*) conversation=$line; result='{"thread":{"id":"t"},"isolatedDynamicTools":true,"instructionSources":[]}' ;;
        *'"method":"mcpServerStatus/list"'* | *'"method":"hooks/list"'*) result='{"data":[]}' ;;
        *'"method":"turn/start"'*) result='{"turn":{"id":"u"}}' ;;
    esac
    [ -z "$id" ] || echo "{\"id\":$id,\"result\":$result}"
    case "$line" in *'"method":"turn/start"'*)
        printf '[%s,%s]\n' "$conversation" "$line" >> "$here/asked"
        echo '{"method":"item/completed","params":{"threadId":"t","item":{"type":"agentMessage","id":"m","text":"A made-up answer."}}}'
        echo '{"method":"turn/completed","params":{"threadId":"t","turn":{"status":"completed"}}}' ;;
    esac
done
