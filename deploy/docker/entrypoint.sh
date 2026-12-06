#!/usr/bin/env bash
set -euo pipefail

EVA_HOME="${EVA_HOME:-/data}"
export EVA_HOME

mkdir -p "$EVA_HOME"

CONFIG_FILE="$EVA_HOME/eva.toml"
SECRETS_FILE="$EVA_HOME/secrets.env"

if [ ! -f "$CONFIG_FILE" ]; then
    cat >"$CONFIG_FILE" <<'EOF'
# Generated automatically on first container start.
chat_engine = "harness"

[server]
bind = "0.0.0.0:4310"

[telegram]
enabled = false
EOF
    chmod 600 "$CONFIG_FILE"
    echo "[eva-entrypoint] initialized default config at $CONFIG_FILE"
fi

if [ -z "${EVA_API_BEARER_TOKEN:-}" ] && [ ! -f "$SECRETS_FILE" ]; then
    token="$(od -An -tx1 -N32 /dev/urandom | tr -d ' \n')"
    umask 077
    printf 'EVA_API_BEARER_TOKEN=%s\n' "$token" >"$SECRETS_FILE"
    chmod 600 "$SECRETS_FILE"
    unset token
    echo "[eva-entrypoint] generated EVA_API_BEARER_TOKEN in $SECRETS_FILE (read it with: docker compose exec eva cat $SECRETS_FILE)"
fi

exec eva-d "$@"
