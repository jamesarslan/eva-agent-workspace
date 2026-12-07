#!/usr/bin/env bash
set -euo pipefail

EVA_HOME="${EVA_HOME:-/data}"
export EVA_HOME

mkdir -p "$EVA_HOME"

CONFIG_FILE="$EVA_HOME/eva.toml"
SECRETS_FILE="$EVA_HOME/secrets.env"

# EVA_PORT is the port Eva listens on. Empty counts as not set: then a new eva.toml gets 4310
# and an existing eva.toml is left as it is.
EVA_PORT="${EVA_PORT:-}"
if [ -n "$EVA_PORT" ]; then
    if ! [[ "$EVA_PORT" =~ ^[1-9][0-9]{0,4}$ ]] || [ "$EVA_PORT" -gt 65535 ]; then
        echo "[eva-entrypoint] EVA_PORT must be a number from 1 to 65535, but it is '$EVA_PORT'. Eva was not started." >&2
        exit 2
    fi
fi

# The sign-in token comes first: changing the port below needs one.
if [ -z "${EVA_API_BEARER_TOKEN:-}" ] && [ ! -f "$SECRETS_FILE" ]; then
    token="$(od -An -tx1 -N32 /dev/urandom | tr -d ' \n')"
    umask 077
    printf 'EVA_API_BEARER_TOKEN=%s\n' "$token" >"$SECRETS_FILE"
    chmod 600 "$SECRETS_FILE"
    unset token
    echo "[eva-entrypoint] generated EVA_API_BEARER_TOKEN in $SECRETS_FILE (read it with: docker compose exec eva cat $SECRETS_FILE)"
fi

if [ ! -f "$CONFIG_FILE" ]; then
    cat >"$CONFIG_FILE" <<EOF
# Generated automatically on first container start.
chat_engine = "harness"

[server]
bind = "0.0.0.0:${EVA_PORT:-4310}"

[telegram]
enabled = false
EOF
    chmod 600 "$CONFIG_FILE"
    echo "[eva-entrypoint] initialized default config at $CONFIG_FILE"
elif [ -n "$EVA_PORT" ] && ! grep -Eq "^[[:space:]]*bind[[:space:]]*=.*:${EVA_PORT}[\"'][[:space:]]*(#.*)?\$" "$CONFIG_FILE"; then
    # eva.toml exists and no bind line ends in this port, so write the port. A bind line that
    # already ends in it is kept as it is, including a hand-set address such as 127.0.0.1.
    # `eva serve lan` replaces the file, so its permissions are put back afterwards. The token is
    # read from the environment or from secrets.env and is not written anywhere.
    config_mode="$(stat -c '%a' "$CONFIG_FILE")"
    if ! (umask 077 && eva serve lan --port "$EVA_PORT" --apply >/dev/null); then
        echo "[eva-entrypoint] could not write port $EVA_PORT (EVA_PORT) to $CONFIG_FILE, so Eva was not started. Make the file and its folder writable, or set the port in its [server] bind line yourself and remove EVA_PORT." >&2
        exit 1
    fi
    chmod "$config_mode" "$CONFIG_FILE"
    echo "[eva-entrypoint] EVA_PORT is $EVA_PORT: set [server].bind to 0.0.0.0:$EVA_PORT in $CONFIG_FILE"
fi

exec eva-d "$@"
