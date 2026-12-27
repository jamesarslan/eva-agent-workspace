#!/bin/sh
# Removes what install.sh installed: the program and its link. Chats, settings and saved keys stay.
#   --all   removes them too, after a question
#   --yes   with --all: without the question
set -eu

all= yes=
for word in "$@"; do
    case "$word" in
        --all) all=1 ;;
        --yes) yes=--yes ;;
        *) printf 'Use: uninstall.sh [--all [--yes]]\n' >&2; exit 2 ;;
    esac
done

self=$0
while [ -L "$self" ]; do
    to=$(readlink "$self")
    case "$to" in /*) self=$to ;; *) self=$(dirname -- "$self")/$to ;; esac
done
agent_dir=$(CDPATH='' cd -- "$(dirname -- "$self")" && pwd -P)
if [ ! -f "$agent_dir/link" ] || [ ! -f "$agent_dir/made" ]; then
    printf 'Nothing was removed. %s was not made by install.sh.\n' "$agent_dir" >&2
    exit 1
fi

if [ ! -w "$agent_dir" ]; then
    printf 'Nothing was removed. Your account may not write to %s.\n' "$agent_dir" >&2
    exit 1
fi

if [ -n "$all" ]; then
    # The program knows its folder and which keys it put into the password store of the system.
    "$agent_dir/eva" forget $yes || { printf 'Nothing was removed.\n' >&2; exit 1; }
fi

link=$(cat "$agent_dir/link")
made=$(cat "$agent_dir/made")
if [ "$(readlink "$link" 2>/dev/null)" = "$agent_dir/eva" ]; then
    rm -f "${link:?}"
fi
for file in eva LICENSE THIRD-PARTY-NOTICES.txt link made uninstall.sh; do
    rm -f "${agent_dir:?}/${file:?}"
done
# Folders that the installation made go when they are empty.
printf '%s\n' "$made" | while IFS= read -r folder; do
    [ -z "$folder" ] || rmdir "$folder" 2>/dev/null || :
done
printf 'Removed the program.\n'
[ -n "$all" ] || printf 'Your chats and settings are still there. They are gone only with --all.\n'
