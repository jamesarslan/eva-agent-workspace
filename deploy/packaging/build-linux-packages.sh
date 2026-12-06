#!/usr/bin/env bash
# Build .deb and .rpm packages from a Linux `xtask dist` tarball.
#
# Usage:
#   deploy/packaging/build-linux-packages.sh <tarball> [output-dir]
# Example:
#   deploy/packaging/build-linux-packages.sh target/dist/eva-0.11.0-linux-x86_64.tar.gz target/packages
#
# Requires:
#   - `dpkg-deb` (or `fpm`) for `.deb`
#   - `fpm` (with `rpmbuild`) for `.rpm`
set -euo pipefail

if [ "$#" -lt 1 ] || [ "$#" -gt 2 ]; then
    echo "Usage: $0 <tarball> [output-dir]" >&2
    exit 2
fi

TARBALL="$1"
OUT_DIR="${2:-target/packages}"

if [ ! -f "$TARBALL" ]; then
    echo "Tarball not found: $TARBALL" >&2
    exit 1
fi

BASENAME="$(basename "$TARBALL")"
if [[ "$BASENAME" =~ ^eva-([0-9]+\.[0-9]+\.[0-9]+[^-]*)-linux-(x86_64|aarch64)\.tar\.gz$ ]]; then
    VERSION="${BASH_REMATCH[1]}"
    RAW_ARCH="${BASH_REMATCH[2]}"
else
    echo "Unexpected tarball name (expected eva-<version>-linux-<x86_64|aarch64>.tar.gz): $BASENAME" >&2
    exit 1
fi

case "$RAW_ARCH" in
    x86_64)
        DEB_ARCH="amd64"
        RPM_ARCH="x86_64"
        ;;
    aarch64)
        DEB_ARCH="arm64"
        RPM_ARCH="aarch64"
        ;;
esac

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
SYSTEMD_UNIT="$REPO_ROOT/deploy/vps/eva-d.service"

WORK_DIR="$(mktemp -d "${TMPDIR:-/tmp}/eva-pkg.XXXXXX")"
trap 'rm -rf "$WORK_DIR"' EXIT

mkdir -p "$OUT_DIR" "$WORK_DIR/extract" "$WORK_DIR/root/usr/bin" "$WORK_DIR/root/usr/lib/systemd/user"
tar -xzf "$TARBALL" -C "$WORK_DIR/extract"

TOP_DIR="$(find "$WORK_DIR/extract" -mindepth 1 -maxdepth 1 -type d | head -n 1)"
if [ -z "$TOP_DIR" ]; then
    echo "Failed to locate top-level directory inside $TARBALL" >&2
    exit 1
fi

for bin in eva eva-d wb; do
    if [ ! -f "$TOP_DIR/$bin" ]; then
        echo "Missing binary in tarball: $bin" >&2
        exit 1
    fi
    install -m 0755 "$TOP_DIR/$bin" "$WORK_DIR/root/usr/bin/$bin"
done

if [ -f "$SYSTEMD_UNIT" ]; then
    install -m 0644 "$SYSTEMD_UNIT" "$WORK_DIR/root/usr/lib/systemd/user/eva-d.service"
fi

BUILT=0

if command -v dpkg-deb >/dev/null 2>&1; then
    DEB_STAGE="$WORK_DIR/deb"
    mkdir -p "$DEB_STAGE/DEBIAN"
    cp -a "$WORK_DIR/root/." "$DEB_STAGE/"
    cat >"$DEB_STAGE/DEBIAN/control" <<EOF
Package: eva
Version: ${VERSION}
Section: utils
Priority: optional
Architecture: ${DEB_ARCH}
Maintainer: Eva Maintainers <maintainers@example.com>
Description: Eva daemon, CLI, and workbench tools
 Self-hosted personal AI assistant daemon (eva-d), command-line client (eva),
 and workbench CLI (wb).
EOF
    DEB_OUT="$OUT_DIR/eva_${VERSION}_${DEB_ARCH}.deb"
    dpkg-deb --build --root-owner-group "$DEB_STAGE" "$DEB_OUT" >/dev/null
    echo "Built $DEB_OUT"
    BUILT=$((BUILT + 1))
elif command -v fpm >/dev/null 2>&1; then
    DEB_OUT="$OUT_DIR/eva_${VERSION}_${DEB_ARCH}.deb"
    fpm -s dir -t deb -n eva -v "$VERSION" -a "$DEB_ARCH" \
        --description "Eva daemon, CLI, and workbench tools" \
        --maintainer "Eva Maintainers <maintainers@example.com>" \
        -C "$WORK_DIR/root" -p "$DEB_OUT" .
    echo "Built $DEB_OUT"
    BUILT=$((BUILT + 1))
else
    echo "Skipping .deb: neither dpkg-deb nor fpm is installed" >&2
fi

if command -v fpm >/dev/null 2>&1; then
    RPM_OUT="$OUT_DIR/eva-${VERSION}-1.${RPM_ARCH}.rpm"
    fpm -s dir -t rpm -n eva -v "$VERSION" -a "$RPM_ARCH" \
        --description "Eva daemon, CLI, and workbench tools" \
        --maintainer "Eva Maintainers <maintainers@example.com>" \
        -C "$WORK_DIR/root" -p "$RPM_OUT" .
    echo "Built $RPM_OUT"
    BUILT=$((BUILT + 1))
else
    echo "Skipping .rpm: fpm is not installed" >&2
fi

if [ "$BUILT" -eq 0 ]; then
    echo "No packages built: install dpkg-deb and/or fpm" >&2
    exit 1
fi
