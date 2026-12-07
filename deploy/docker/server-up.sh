#!/usr/bin/env bash
# Start Eva in Docker as your own user, with your home folder, so she can use the tools
# already installed there ("server mode"). Read "server mode" in docs/hosting.md first: the
# container is packaging, not a sandbox.
#
#   deploy/docker/server-up.sh             start Eva, or start her again after a change
#   deploy/docker/server-up.sh --dry-run   say what would be done, and change nothing
#
# Optional settings, read from the environment:
#   EVA_PORT        the port Eva listens on (default 4310)
#   EVA_DATA_DIR    the folder for Eva's data (default $HOME/eva-server-data)
#   EVA_IMAGE       the image to run (default: the published image)
#   EVA_CONTAINER   the container's name (default eva-server)
set -euo pipefail

usage() {
    sed -n '2,13p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'
}

DRY_RUN=0
for arg in "$@"; do
    case "$arg" in
        --dry-run) DRY_RUN=1 ;;
        -h | --help)
            usage
            exit 0
            ;;
        *)
            echo "Unknown option: $arg" >&2
            usage >&2
            exit 2
            ;;
    esac
done

if [ "$(id -u)" -eq 0 ]; then
    echo "Do not run this as root or with sudo. Eva would then run as root and use root's home folder." >&2
    echo "Run it as the user whose tools Eva should use. That user must be allowed to run docker." >&2
    exit 1
fi

if [ -z "${HOME:-}" ] || [ ! -d "$HOME" ]; then
    echo "HOME does not name a folder, so there is no home folder to give Eva." >&2
    exit 1
fi

EVA_UID="$(id -u)"
EVA_GID="$(id -g)"
EVA_PORT="${EVA_PORT:-4310}"
EVA_DATA_DIR="${EVA_DATA_DIR:-$HOME/eva-server-data}"
EVA_IMAGE="${EVA_IMAGE:-ghcr.io/jamesarslan/eva-agent-workspace:latest}"
EVA_CONTAINER="${EVA_CONTAINER:-eva-server}"
export EVA_UID EVA_GID EVA_PORT EVA_DATA_DIR EVA_IMAGE EVA_CONTAINER

if ! [[ "$EVA_PORT" =~ ^[1-9][0-9]{0,4}$ ]] || [ "$EVA_PORT" -gt 65535 ]; then
    echo "EVA_PORT must be a number from 1 to 65535, but it is '$EVA_PORT'." >&2
    exit 2
fi

case "$EVA_DATA_DIR" in
    /*) ;;
    *)
        echo "EVA_DATA_DIR must be a full path that starts with /, but it is '$EVA_DATA_DIR'." >&2
        exit 2
        ;;
esac

if ! command -v docker >/dev/null 2>&1; then
    echo "The docker command was not found. Install Docker first." >&2
    exit 1
fi
if ! docker compose version >/dev/null 2>&1; then
    echo "This Docker has no 'docker compose' command. Install the Docker Compose plugin first." >&2
    exit 1
fi
if ! docker info >/dev/null 2>&1; then
    echo "Docker does not answer for this user. Start Docker, or allow this user to run docker." >&2
    exit 1
fi
# Rootless Docker shifts user ids, so Eva would not be your user inside the container and could
# not write to the data folder or your home folder.
if docker info --format '{{.SecurityOptions}}' 2>/dev/null | grep -q 'name=rootless'; then
    echo "This Docker runs in rootless mode, where server mode does not work: Eva would not be your user inside the container." >&2
    echo "Use the install without Docker instead (deploy/vps/eva-d.service)." >&2
    exit 1
fi

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
COMPOSE_FILE_PATH="$SCRIPT_DIR/compose.server.yml"
if [ ! -f "$COMPOSE_FILE_PATH" ]; then
    echo "$COMPOSE_FILE_PATH is missing. Keep server-up.sh next to compose.server.yml." >&2
    exit 1
fi
UP_CMD=(docker compose -f "$COMPOSE_FILE_PATH" up -d)

# Is the port free? When this container already runs, the port is its own, so do not look.
already_running="$(docker inspect -f '{{.State.Running}}' "$EVA_CONTAINER" 2>/dev/null || true)"
if [ "$already_running" != "true" ] && command -v ss >/dev/null 2>&1; then
    if ss -ltn 2>/dev/null | awk '{print $4}' | grep -Eq ":${EVA_PORT}\$"; then
        other_port=4311
        if [ "$EVA_PORT" = 4311 ]; then other_port=4312; fi
        echo "Port $EVA_PORT is already in use on this computer, perhaps by an Eva installed without Docker." >&2
        echo "Choose another port, for example:  EVA_PORT=$other_port $0" >&2
        exit 1
    fi
fi

if [ -e "$EVA_DATA_DIR" ]; then
    if [ ! -d "$EVA_DATA_DIR" ] || [ ! -O "$EVA_DATA_DIR" ] || [ ! -w "$EVA_DATA_DIR" ]; then
        echo "$EVA_DATA_DIR must be a folder that belongs to you and that you can write to." >&2
        echo "Fix that, or name another folder with EVA_DATA_DIR." >&2
        exit 1
    fi
fi

if [ "$DRY_RUN" -eq 1 ]; then
    echo "Dry run: nothing was changed. Without --dry-run this would:"
    if [ ! -e "$EVA_DATA_DIR" ]; then
        echo "  create the data folder $EVA_DATA_DIR, readable by you only"
    else
        echo "  keep the data folder $EVA_DATA_DIR"
    fi
    echo "  start the container $EVA_CONTAINER from the image $EVA_IMAGE"
    echo "    as user $EVA_UID, group $EVA_GID (you)"
    echo "    on this computer's own network, listening on port $EVA_PORT"
    echo "    with $HOME readable and writable at the same path"
    echo "    with /etc/passwd and /etc/group read-only"
    echo "  by running: ${UP_CMD[*]}"
    echo "  then wait until Eva answers on http://127.0.0.1:$EVA_PORT/api/health"
    exit 0
fi

# The data folder must exist and belong to you before the container starts. If Docker made
# it, it would belong to root and Eva could not write her sign-in token there.
if [ ! -e "$EVA_DATA_DIR" ]; then
    mkdir -p "$EVA_DATA_DIR"
    chmod 700 "$EVA_DATA_DIR"
    echo "Created the data folder $EVA_DATA_DIR."
fi

"${UP_CMD[@]}"

echo "Waiting for Eva to answer on port $EVA_PORT (up to 2 minutes)..."
health=""
for _ in $(seq 1 60); do
    state="$(docker inspect -f '{{.State.Status}}' "$EVA_CONTAINER" 2>/dev/null || echo missing)"
    health="$(docker inspect -f '{{if .State.Health}}{{.State.Health.Status}}{{else}}none{{end}}' "$EVA_CONTAINER" 2>/dev/null || echo missing)"
    if [ "$health" = "healthy" ]; then
        break
    fi
    if [ "$state" != "running" ] && [ "$state" != "created" ]; then
        echo "Eva stopped right after she started (the container is '$state'). Read why with:  docker logs $EVA_CONTAINER" >&2
        exit 1
    fi
    sleep 2
done

if [ "$health" != "healthy" ]; then
    echo "Eva did not answer on port $EVA_PORT within 2 minutes. Read why with:  docker logs $EVA_CONTAINER" >&2
    exit 1
fi

echo "Eva is running: http://127.0.0.1:$EVA_PORT"
echo "Unless eva.toml names another address, Eva listens on every network address of this computer:"
echo "from another computer, use this computer's address with port $EVA_PORT."
echo "To sign in a browser, on this computer or another one, make a one-time link with:"
echo "  docker exec -it $EVA_CONTAINER eva connect"
echo "To stop Eva:  docker stop $EVA_CONTAINER"
