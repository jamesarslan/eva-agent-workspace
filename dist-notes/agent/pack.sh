#!/bin/sh
# pack.sh PROGRAM NAME FOLDER: the archive that install.sh downloads, and its checksum.
#   ./pack.sh target/release/eva linux-x86_64 dist
set -eu
here=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
program=$1 name=eva-agent-$2.tar.gz out=$3
work=$(mktemp -d "${TMPDIR:-/tmp}/eva-pack.XXXXXX")
trap 'rm -rf "${work:?}"' EXIT
trap 'exit 1' HUP INT TERM
cp "$program" "$work/eva"
cp "$here/uninstall.sh" "$here/LICENSE" "$here/THIRD-PARTY-NOTICES.txt" "$work/"
chmod 755 "$work/eva" "$work/uninstall.sh"
export COPYFILE_DISABLE=1 # macOS would add a file for each attribute
mkdir -p "$out"
tar -czf "$out/$name" -C "$work" eva uninstall.sh LICENSE THIRD-PARTY-NOTICES.txt
cd "$out"
if command -v sha256sum >/dev/null 2>&1; then sha256sum "$name"; else shasum -a 256 "$name"; fi >"$name.sha256"
cat "$name.sha256"
